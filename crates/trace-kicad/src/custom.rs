//! A project's custom rules (`.kicad_dru`) as Trace rules. A rule that
//! asks something Trace's scopes cannot is kept, switched off, with what
//! it said as its comment.

use crate::items::plain;
use crate::sexp::{Node, Reader};
use trace_core::board::Rule;
use trace_core::rules::{self, fmt_mil, scope_of, set_param};

/// What the rules may name.
#[derive(Default)]
pub struct World {
    pub classes: Vec<String>,
    /// Each copper layer: KiCad's name and the board's own.
    pub layers: Vec<(String, String)>,
    /// Rule areas with a name.
    pub areas: Vec<String>,
}

/// A condition: what each side of a pair must be, as a scope.
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Known(bool),
    /// Side (0 is A, 1 is B) and scope term.
    One(usize, String),
    Not(Box<Ask>),
    And(Vec<Ask>),
    Or(Vec<Ask>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Text(String),
    Sign(&'static str),
}

fn tokens(s: &str) -> Option<Vec<Tok>> {
    const SIGNS: [&str; 13] = [
        "&&", "||", "==", "!=", ">=", "<=", "!", "(", ")", ",", ">", "<", ".",
    ];
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    while let Some(c) = rest.chars().next() {
        if c == '\'' || c == '"' {
            let end = rest[1..].find(c)?;
            out.push(Tok::Text(rest[1..=end].to_string()));
            rest = &rest[end + 2..];
        } else if c.is_alphanumeric() || c == '_' {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            out.push(Tok::Word(rest[..end].to_string()));
            rest = &rest[end..];
        } else {
            let s = SIGNS.iter().find(|s| rest.starts_with(**s))?;
            out.push(Tok::Sign(s));
            rest = &rest[s.len()..];
        }
        rest = rest.trim_start();
    }
    Some(out)
}

struct Reading<'a> {
    t: Vec<Tok>,
    i: usize,
    world: &'a World,
}

/// KiCad's pattern match: `*` and `?`, without case.
fn like(pattern: &str, s: &str) -> bool {
    fn go(p: &[char], s: &[char]) -> bool {
        match p.first() {
            None => s.is_empty(),
            Some('*') => (0..=s.len()).any(|k| go(&p[1..], &s[k..])),
            Some('?') => !s.is_empty() && go(&p[1..], &s[1..]),
            Some(c) => s.first() == Some(c) && go(&p[1..], &s[1..]),
        }
    }
    let v = |s: &str| s.to_lowercase().chars().collect::<Vec<_>>();
    go(&v(pattern), &v(s))
}

/// Any of the names a pattern takes, as scope terms.
fn any_of<'a>(
    side: usize,
    term: &str,
    pattern: &str,
    names: impl Iterator<Item = &'a String>,
) -> Ask {
    let v: Vec<Ask> = names
        .filter(|n| like(pattern, n))
        .map(|n| Ask::One(side, scope_of(term, n)))
        .collect();
    tidy(Ask::Or(v))
}

/// Without the parts whose answer is known.
fn tidy(a: Ask) -> Ask {
    match a {
        Ask::Not(x) => match tidy(*x) {
            Ask::Known(v) => Ask::Known(!v),
            Ask::Not(y) => *y,
            x => Ask::Not(Box::new(x)),
        },
        Ask::And(v) | Ask::Or(v) if v.len() == 1 => tidy(v.into_iter().next().unwrap()),
        Ask::And(v) => gather(v, true),
        Ask::Or(v) => gather(v, false),
        a => a,
    }
}

fn gather(v: Vec<Ask>, and: bool) -> Ask {
    let mut out = Vec::new();
    for a in v {
        match (tidy(a), and) {
            (Ask::Known(x), _) if x == and => {}
            (Ask::Known(x), _) => return Ask::Known(x),
            (Ask::And(v), true) | (Ask::Or(v), false) => out.extend(v),
            (a, _) => out.push(a),
        }
    }
    match (out.len(), and) {
        (0, _) => Ask::Known(and),
        (1, _) => out.remove(0),
        (_, true) => Ask::And(out),
        (_, false) => Ask::Or(out),
    }
}

impl Reading<'_> {
    fn sign(&mut self, s: &str) -> bool {
        let hit = matches!(self.t.get(self.i), Some(Tok::Sign(x)) if *x == s);
        self.i += usize::from(hit);
        hit
    }

    fn word(&mut self) -> Option<String> {
        let Tok::Word(w) = self.t.get(self.i)? else {
            return None;
        };
        self.i += 1;
        Some(w.clone())
    }

    fn text(&mut self) -> Option<String> {
        let Tok::Text(w) = self.t.get(self.i)? else {
            return None;
        };
        self.i += 1;
        Some(w.clone())
    }

    fn or(&mut self) -> Option<Ask> {
        let mut v = vec![self.and()?];
        while self.sign("||") {
            v.push(self.and()?);
        }
        Some(Ask::Or(v))
    }

    fn and(&mut self) -> Option<Ask> {
        let mut v = vec![self.one()?];
        while self.sign("&&") {
            v.push(self.one()?);
        }
        Some(Ask::And(v))
    }

    fn one(&mut self) -> Option<Ask> {
        if self.sign("!") {
            return Some(Ask::Not(Box::new(self.one()?)));
        }
        if self.sign("(") {
            let a = self.or()?;
            return self.sign(")").then_some(a);
        }
        let side = match &*self.word()? {
            "A" => 0,
            "B" => 1,
            _ => return None,
        };
        if !self.sign(".") {
            return None;
        }
        let what = self.word()?.to_ascii_lowercase();
        if self.sign("(") {
            let mut args = Vec::new();
            while !self.sign(")") {
                args.push(self.text()?);
                self.sign(",");
            }
            return self.call(side, &what, &args);
        }
        let equal = if self.sign("==") {
            true
        } else if self.sign("!=") {
            false
        } else {
            return None;
        };
        let a = match self.text() {
            Some(v) => self.property(side, &what, &plain(&v))?,
            None => {
                // The two of a pair: only objects of one layer and of two
                // nets are compared.
                let other = self.word()?;
                let same = self.sign(".") && self.word()?.eq_ignore_ascii_case(&what);
                if !same || !matches!(&*other, "A" | "B") {
                    return None;
                }
                match &*what {
                    // Only what lies on one layer has a layer to compare.
                    "layer" => {
                        let through = ["IsVia", "IsTHPad"].into_iter();
                        let one = |s: usize, t: &str| Ask::Not(Box::new(Ask::One(s, t.into())));
                        Ask::And(through.flat_map(|t| [one(0, t), one(1, t)]).collect())
                    }
                    "net" | "netname" => Ask::Known(false),
                    _ => return None,
                }
            }
        };
        Some(if equal { a } else { Ask::Not(Box::new(a)) })
    }

    fn property(&self, side: usize, what: &str, v: &str) -> Option<Ask> {
        let one = |s: String| Some(Ask::One(side, s));
        match what {
            "netclass" => Some(self.class(side, v)),
            "netname" if v.contains(['*', '?']) => {
                one(format!("Net Like '{}'", v.replace('\'', "")))
            }
            "netname" => one(scope_of("InNet", v)),
            "layer" => self.layer(side, v),
            "reference" => one(scope_of("InComponent", v)),
            "type" => match &*v.to_ascii_lowercase() {
                "track" => one("(IsTrack Or IsArc)".into()),
                "via" => one("IsVia".into()),
                "pad" => one("IsPad".into()),
                "zone" => one("InPolygon".into()),
                _ => None,
            },
            "pad_type" => match &*v.to_ascii_lowercase() {
                "smd" => one("IsSMDPad".into()),
                "through-hole" => one("IsTHPad".into()),
                _ => None,
            },
            _ => None,
        }
    }

    /// A class by name or pattern; nets of none are of Default.
    fn class(&self, side: usize, v: &str) -> Ask {
        let named = any_of(side, "InNetClass", v, self.world.classes.iter());
        if !like(v, "Default") {
            return named;
        }
        let other = any_of(side, "InNetClass", "*", self.world.classes.iter());
        tidy(Ask::Or(vec![named, Ask::Not(Box::new(other))]))
    }

    fn layer(&self, side: usize, v: &str) -> Option<Ask> {
        let hits = self.world.layers.iter();
        let hits = hits.filter(|(a, b)| like(v, a) || like(v, b));
        let v: Vec<Ask> = hits
            .map(|(_, own)| Ask::One(side, scope_of("OnLayer", own)))
            .collect();
        (!v.is_empty()).then_some(Ask::Or(v))
    }

    fn call(&self, side: usize, what: &str, args: &[String]) -> Option<Ask> {
        let arg = args.first().map_or("", |s| s.as_str());
        let areas = |term: &str| any_of(side, term, arg, self.world.areas.iter());
        match what {
            "hasnetclass" | "hasexactnetclass" => Some(self.class(side, arg)),
            "indiffpair" if arg == "*" => Some(Ask::One(side, "InAnyDifferentialPair".into())),
            "indiffpair" if arg.contains(['*', '?']) => {
                let v = format!("InAnyDifferentialPair And Net Like '{arg}'");
                Some(Ask::One(side, format!("({v})")))
            }
            "indiffpair" => Some(Ask::One(side, scope_of("InDifferentialPair", arg))),
            "intersectsarea" | "insidearea" => Some(areas("TouchesRoom")),
            "enclosedbyarea" => Some(areas("WithinRoom")),
            "memberoffootprint" | "memberof" if !arg.contains(['*', '?', ':']) => {
                Some(Ask::One(side, scope_of("InComponent", arg)))
            }
            "existsonlayer" => self.layer(side, arg),
            _ => None,
        }
    }
}

/// The one side a condition asks about.
fn side_of(a: &Ask) -> Option<usize> {
    match a {
        Ask::Known(_) => None,
        Ask::One(s, _) => Some(*s),
        Ask::Not(a) => side_of(a),
        Ask::And(v) | Ask::Or(v) => {
            let s = side_of(v.first()?)?;
            v.iter().all(|a| side_of(a) == Some(s)).then_some(s)
        }
    }
}

fn write(a: &Ask, inner: bool) -> String {
    let join = |v: &[Ask], w: &str| {
        let s: Vec<String> = v.iter().map(|a| write(a, true)).collect();
        let s = s.join(w);
        if inner {
            format!("({s})")
        } else {
            s
        }
    };
    match a {
        Ask::Known(v) => if *v { "All" } else { "Not All" }.into(),
        Ask::One(_, s) => s.clone(),
        Ask::Not(a) => format!("Not {}", write(a, true)),
        Ask::And(v) => join(v, " And "),
        Ask::Or(v) => join(v, " Or "),
    }
}

/// The scopes of A and B; `None` for a condition Trace cannot follow,
/// `Some(None)` for one that is never so.
fn scopes(cond: &str, layers: Option<Ask>, world: &World) -> Option<Option<[String; 2]>> {
    let mut all = Vec::from_iter(layers);
    if !cond.trim().is_empty() {
        let mut r = Reading {
            t: tokens(cond)?,
            i: 0,
            world,
        };
        let a = r.or()?;
        if r.i != r.t.len() {
            return None;
        }
        all.push(a);
    }
    let parts = match tidy(Ask::And(all)) {
        Ask::Known(false) => return Some(None),
        Ask::Known(true) => Vec::new(),
        Ask::And(v) => v,
        a => vec![a],
    };
    let mut out = [Vec::new(), Vec::new()];
    for a in parts {
        out[side_of(&a)?].push(a);
    }
    Some(Some(out.map(|v| write(&tidy(Ask::And(v)), false))))
}

/// A length as a rule file writes it: 0.2mm, 8mil, 0.01in; mm by default.
fn length(s: &str) -> Option<f64> {
    let s = s.trim();
    let cut = s
        .find(|c: char| c.is_ascii_alphabetic() || c == '"')
        .unwrap_or(s.len());
    let v: f64 = s[..cut].trim().parse().ok()?;
    Some(match s[cut..].trim() {
        "" | "mm" => v,
        "um" => v / 1000.0,
        "mil" | "mils" => v * 0.0254,
        "in" | "\"" => v * 25.4,
        _ => return None,
    })
}

struct Limit {
    kind: String,
    min: Option<String>,
    best: Option<String>,
    max: Option<String>,
}

impl Limit {
    fn of(n: &Node) -> Limit {
        let get = |k: &str| n.string(k);
        Limit {
            kind: n.text(1).unwrap_or_default().into_owned(),
            min: get("min"),
            best: get("opt"),
            max: get("max"),
        }
    }

    fn mm(&self) -> [Option<f64>; 3] {
        [&self.min, &self.best, &self.max].map(|v| v.as_deref().and_then(length))
    }
}

type Params = Vec<(&'static str, String)>;

/// Trace's rule for a KiCad constraint and its parameters.
fn params(l: &Limit) -> Option<(&'static str, Params)> {
    let [min, best, max] = l.mm();
    let mil = |v: f64| fmt_mil(v / 0.0254);
    let put = |v: &[(&'static str, Option<f64>)]| -> Params {
        (v.iter())
            .filter_map(|(k, v)| Some((*k, mil((*v)?))))
            .collect()
    };
    let low = Some(min.unwrap_or(0.0));
    let high = |to: f64| Some(max.unwrap_or(best.or(min).unwrap_or(0.0).max(to)));
    let gap = |k: &'static str| put(&[(k, Some(min.unwrap_or(0.0)))]);
    Some(match &*l.kind {
        "clearance" => ("Clearance", put(&[("GAP", low), ("GENERICCLEARANCE", low)])),
        "track_width" => (
            "Width",
            put(&[
                ("MINLIMIT", low),
                ("PREFEREDWIDTH", best.or(min).or(max)),
                ("MAXLIMIT", high(25.4)),
            ]),
        ),
        "diff_pair_gap" => (
            "DiffPairsRouting",
            put(&[
                ("MINLIMIT", low),
                ("MOSTFREQGAP", best.or(min).or(max)),
                ("MAXLIMIT", high(1.0)),
            ]),
        ),
        "diff_pair_uncoupled" => ("DiffPairsRouting", put(&[("MAXUNCOUPLEDLENGTH", max)])),
        "via_diameter" => (
            "RoutingVias",
            put(&[
                ("MINWIDTH", low),
                ("WIDTH", best.or(min).or(max)),
                ("MAXWIDTH", max),
            ]),
        ),
        "hole_size" => (
            "HoleSize",
            put(&[("MINLIMIT", low), ("MAXLIMIT", high(25.4))]),
        ),
        "length" => (
            "Length",
            put(&[("MINLIMIT", low), ("MAXLIMIT", high(2540.0))]),
        ),
        "annular_width" => ("MinimumAnnularRing", gap("MINIMUMRING")),
        "edge_clearance" => ("BoardOutlineClearance", gap("GAP")),
        "hole_to_hole" => ("HoleToHoleClearance", gap("GAP")),
        "courtyard_clearance" => ("ComponentClearance", gap("GAP")),
        "via_count" => (
            "MaximumViaCount",
            vec![("LIMIT", l.max.clone().filter(|m| m.parse::<u32>().is_ok())?)],
        ),
        _ => return None,
    })
}

/// The rules of a `.kicad_dru`, the ones that win first: KiCad takes the
/// last that fits.
pub fn read(text: &str, world: &World) -> Vec<Rule> {
    // The file is a run of lists, with no one list around them.
    let whole = format!("(rules {})", without_comments(text));
    let Ok(top) = Reader::whole(&whole, &["rules"]) else {
        return Vec::new();
    };
    let mut out: Vec<Rule> = Vec::new();
    let listed: Vec<&Node> = top.all("rule").collect();
    for n in listed.into_iter().rev() {
        let name = n.text(1).unwrap_or_default();
        let name = name.trim_matches(|c: char| !c.is_alphanumeric());
        let cond = n.string("condition").unwrap_or_default();
        let layer = n.string("layer");
        let on = layer.as_deref().map(|l| on_layers(l, world));
        let found = match on {
            Some(None) => None,
            Some(Some(a)) => scopes(&cond, Some(a), world),
            None => scopes(&cond, None, world),
        };
        if found == Some(None) {
            continue; // of nothing on this board
        }
        let found = found.flatten();
        let off = n.string("severity").as_deref() == Some("ignore");
        let mut made: Vec<(&'static str, Params)> = Vec::new();
        for c in n.all("constraint") {
            let l = Limit::of(c);
            let Some((kind, p)) = params(&l) else {
                continue;
            };
            // A via's hole is in its style too.
            if l.kind == "hole_size" {
                let v = made.iter_mut().find(|m| m.0 == "RoutingVias");
                if let (Some((_, v)), Some((_, m))) = (v, p.first()) {
                    v.push(("MINHOLEWIDTH", m.clone()));
                    v.push(("HOLEWIDTH", m.clone()));
                } else if let Some((_, m)) = p.first() {
                    made.push((
                        "RoutingVias",
                        vec![("MINHOLEWIDTH", m.clone()), ("HOLEWIDTH", m.clone())],
                    ));
                }
            }
            match made.iter_mut().find(|m| m.0 == kind) {
                Some(m) => m.1.extend(p),
                None => made.push((kind, p)),
            }
        }
        let many = made.len() > 1;
        for (kind, p) in made {
            let mut r = rules::new_rule(&out, kind);
            r.name = if many {
                format!("{name}_{kind}")
            } else {
                name.to_string()
            };
            if kind == "RoutingVias" {
                // What the rule leaves out is any size.
                for (k, v) in [("MINWIDTH", "0mil"), ("MAXWIDTH", "200mil")] {
                    set_param(&mut r, k, v);
                }
                for (k, v) in [("MINHOLEWIDTH", "0mil"), ("MAXHOLEWIDTH", "200mil")] {
                    set_param(&mut r, k, v);
                }
            }
            for (k, v) in p {
                set_param(&mut r, k, v);
            }
            let both = kind == "Clearance";
            let scope = found.clone().filter(|s| both || s[1] == "All");
            match scope {
                Some([a, b]) => r.scope = if both { vec![a, b] } else { vec![a] },
                None => {
                    r.enabled = false;
                    let at = layer
                        .as_deref()
                        .map_or(String::new(), |l| format!(" on {l}"));
                    let why = format!("KiCad rule{at}, not taken over: {cond}");
                    set_param(&mut r, "COMMENT", why.replace(['|', '\n'], " "));
                }
            }
            r.enabled &= !off;
            out.push(r);
        }
    }
    out
}

fn on_layers(name: &str, world: &World) -> Option<Ask> {
    let n = world.layers.len();
    let take = |f: &dyn Fn(usize) -> bool| {
        let v = (world.layers.iter().enumerate()).filter(|(i, _)| f(*i));
        Ask::Or(
            v.map(|(_, l)| Ask::One(0, scope_of("OnLayer", &l.1)))
                .collect(),
        )
    };
    Some(match name {
        "outer" => take(&|i| i == 0 || i + 1 == n),
        "inner" => take(&|i| i > 0 && i + 1 < n),
        l => {
            let k = world.layers.iter().position(|x| x.0 == l || x.1 == l)?;
            take(&|i| i == k)
        }
    })
}

/// Lines that start with `#` are notes.
fn without_comments(s: &str) -> String {
    let keep = s.lines().filter(|l| !l.trim_start().starts_with('#'));
    keep.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        World {
            classes: s(&["90Ohm-diff", "100Ohm-diff", "Power"]),
            layers: ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"]
                .iter()
                .map(|l| (l.to_string(), l.replace(".Cu", "")))
                .collect(),
            areas: s(&["underFPGA"]),
        }
    }

    fn ask(c: &str) -> Option<Option<[String; 2]>> {
        scopes(c, None, &world())
    }

    #[test]
    fn conditions_become_scopes() {
        let both = ask("(A.NetClass == '*diff*')&&(B.Type == 'Zone')&&(A.Layer == B.Layer)");
        let [a, b] = both.unwrap().unwrap();
        let diff = "(InNetClass('90Ohm-diff') Or InNetClass('100Ohm-diff'))";
        assert_eq!(a, format!("{diff} And Not IsVia And Not IsTHPad"));
        assert_eq!(b, "InPolygon And Not IsVia And Not IsTHPad");
        let [a, _] = ask("A.intersectsArea('underFPGA') || A.inDiffPair('*')")
            .unwrap()
            .unwrap();
        assert_eq!(a, "TouchesRoom('underFPGA') Or InAnyDifferentialPair");
        let [a, _] = ask("A.NetName != '*USB*' && A.Type == 'via'")
            .unwrap()
            .unwrap();
        assert_eq!(a, "Not Net Like '*USB*' And IsVia");
        // A class nothing is in, and what Trace has no term for.
        assert_eq!(ask("A.NetClass == 'HV'"), Some(None));
        assert_eq!(ask("A.fromTo('U1-*','U2-*')"), None);
        assert_eq!(ask("A.NetClass == 'Power' || B.Type == 'Via'"), None);
        assert_eq!(ask("A.NetClass =="), None);
    }

    #[test]
    fn a_rule_file_reads_with_the_last_first() {
        let text = r#"(version 1)
# pairs
(rule "(90_inner"
	(layer inner)
	(condition "A.NetClass == '90Ohm-diff'")
	(constraint track_width (opt 0.125mm))
	(constraint diff_pair_gap (min 0.1mm) (opt 4mil)))
(rule fpga
	(constraint clearance (min 0.1mm))
	(constraint hole_size (min 0.2mm))
	(constraint via_diameter (min 0.4mm))
	(condition "A.intersectsArea('underFPGA')"))
(rule "len" (constraint length (min 42.5mm) (max 43.5mm)) (condition "A.fromTo('a','b')"))
"#;
        let r = read(text, &world());
        let of = |k: &str| r.iter().find(|r| r.kind == k).unwrap();
        assert!(!of("Length").enabled);
        assert!(of("Length").params["COMMENT"].contains("fromTo"));
        let c = of("Clearance");
        assert_eq!(c.name, "fpga_Clearance");
        assert_eq!(c.scope, ["TouchesRoom('underFPGA')", "All"]);
        assert_eq!(c.params["GAP"], "3.937mil");
        assert_eq!(of("RoutingVias").params["MINHOLEWIDTH"], "7.874mil");
        assert_eq!(of("RoutingVias").params["MINWIDTH"], "15.748mil");
        let w = of("Width");
        assert_eq!(
            w.scope,
            ["(OnLayer('In1') Or OnLayer('In2')) And InNetClass('90Ohm-diff')"]
        );
        assert_eq!(w.params["PREFEREDWIDTH"], "4.9213mil");
        let at = |k: &str| r.iter().position(|r| r.kind == k).unwrap();
        assert!(at("Length") < at("Clearance") && at("Clearance") < at("Width"));
    }
}
