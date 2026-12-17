//! IBIS-AMI parameter files (`.ami`): the parameter tree a model's
//! executable reads, as S-expressions. Trace does not run the executable
//! (a vendor DLL or .so); it reads the parameters and takes the ones it
//! recognises by name as its own equaliser: transmit pre and post taps,
//! CTLE peaking and frequency, DFE taps and their limit
//! ([`AmiModel::equaliser`]). The rest are listed, so it is plain what
//! was left out.

use crate::eye::Equaliser;

/// A node of the parameter tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Atom(String),
    List(Vec<Node>),
}

impl Node {
    fn name(&self) -> Option<&str> {
        match self {
            Node::List(v) => match v.first() {
                Some(Node::Atom(a)) => Some(a),
                _ => None,
            },
            Node::Atom(_) => None,
        }
    }

    fn items(&self) -> &[Node] {
        match self {
            Node::List(v) if !v.is_empty() => &v[1..],
            _ => &[],
        }
    }

    fn atoms(&self) -> Vec<&str> {
        self.items()
            .iter()
            .filter_map(|n| match n {
                Node::Atom(a) => Some(a.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Reads S-expressions: lists in brackets, atoms, "quoted strings" and
/// `|` comments to the end of the line.
pub fn parse(text: &str) -> Result<Node, String> {
    let mut stack: Vec<Vec<Node>> = vec![Vec::new()];
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '|' => {
                for d in chars.by_ref() {
                    if d == '\n' {
                        break;
                    }
                }
            }
            '(' => stack.push(Vec::new()),
            ')' => {
                let done = stack.pop().ok_or("too many )")?;
                stack.last_mut().ok_or("too many )")?.push(Node::List(done));
            }
            '"' => {
                let mut s = String::new();
                for d in chars.by_ref() {
                    if d == '"' {
                        break;
                    }
                    s.push(d);
                }
                stack.last_mut().ok_or("bad text")?.push(Node::Atom(s));
            }
            c if c.is_whitespace() => {}
            c => {
                let mut s = String::from(c);
                while let Some(&d) = chars.peek() {
                    if d.is_whitespace() || d == '(' || d == ')' || d == '"' {
                        break;
                    }
                    s.push(d);
                    chars.next();
                }
                stack.last_mut().ok_or("bad text")?.push(Node::Atom(s));
            }
        }
    }
    if stack.len() != 1 {
        return Err(format!("{} brackets left open", stack.len() - 1));
    }
    stack
        .pop()
        .unwrap()
        .into_iter()
        .find(|n| matches!(n, Node::List(_)))
        .ok_or_else(|| "no parameter tree".to_string())
}

/// One parameter: its name, usage (In, Out, InOut, Info), type and the
/// value it has (its Value, else Default, else the typical of a Range or
/// the first of a List).
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub usage: String,
    pub kind: String,
    pub value: Option<String>,
    /// In the Reserved_Parameters branch.
    pub reserved: bool,
}

impl Param {
    pub fn number(&self) -> Option<f64> {
        self.value.as_deref()?.trim().parse().ok()
    }
}

/// A model's parameter file.
#[derive(Clone, Debug, Default)]
pub struct AmiModel {
    /// The tree's root name (the model).
    pub name: String,
    pub params: Vec<Param>,
}

/// The value a parameter's branch gives.
fn value_of(p: &Node) -> Option<String> {
    let mut default = None;
    let mut other = None;
    for it in p.items() {
        let (Some(key), a) = (it.name(), it.atoms()) else {
            continue;
        };
        // AMI 5.0 and earlier wrap the value kinds in (Format ...).
        let (key, a) = if key == "Format" && !a.is_empty() {
            (a[0], a[1..].to_vec())
        } else {
            (key, a)
        };
        match key {
            "Value" => return a.first().map(|s| s.to_string()),
            "Default" => default = a.first().map(|s| s.to_string()),
            "Range" | "List" | "Increment" | "Steps" | "Corner" if other.is_none() => {
                other = a.first().map(|s| s.to_string());
            }
            _ => {}
        }
    }
    default.or(other)
}

fn collect(n: &Node, reserved: bool, out: &mut Vec<Param>) {
    let Some(name) = n.name() else { return };
    let mut usage = String::new();
    let mut kind = String::new();
    let mut leaf = false;
    for it in n.items() {
        match it.name() {
            Some("Usage") => {
                usage = it.atoms().first().unwrap_or(&"").to_string();
                leaf = true;
            }
            Some("Type") => {
                kind = it.atoms().first().unwrap_or(&"").to_string();
                leaf = true;
            }
            Some("Value" | "Default" | "Range" | "List" | "Format") => leaf = true,
            _ => {}
        }
    }
    if leaf {
        out.push(Param {
            name: name.to_string(),
            usage,
            kind,
            value: value_of(n),
            reserved,
        });
        return;
    }
    let reserved = reserved || name == "Reserved_Parameters";
    for it in n.items() {
        if let Node::List(_) = it {
            collect(it, reserved, out);
        }
    }
}

impl AmiModel {
    pub fn read(text: &str) -> Result<AmiModel, String> {
        let root = parse(text)?;
        let mut params = Vec::new();
        for it in root.items() {
            collect(it, false, &mut params);
        }
        Ok(AmiModel {
            name: root.name().unwrap_or("").to_string(),
            params,
        })
    }

    pub fn param(&self, name: &str) -> Option<&Param> {
        self.params
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// `base` with the parameters Trace recognises applied, and a line
    /// per parameter: what it set, or that it was left out.
    pub fn equaliser(&self, base: Equaliser) -> (Equaliser, Vec<String>) {
        let mut eq = base;
        let mut notes = Vec::new();
        let mut taps: Option<u8> = None;
        for p in &self.params {
            if p.reserved {
                continue;
            }
            let n = p.name.to_ascii_lowercase().replace(['-', ' '], "_");
            let has = |k: &[&str]| k.iter().any(|w| n.contains(w));
            let Some(v) = p.number() else {
                notes.push(format!("{}: not a number, left out", p.name));
                continue;
            };
            let set = if has(&["dfe"]) && has(&["limit", "max", "range"]) {
                eq.dfe_limit = v.abs();
                format!("DFE limit {}", v.abs())
            } else if has(&["dfe"]) && has(&["tap", "num", "count", "len"]) && v.fract() == 0.0 {
                let t = v.clamp(0.0, 32.0) as u8;
                taps = Some(t);
                format!("DFE {t} taps")
            } else if has(&["dfe"]) && has(&["mode", "enable", "on"]) {
                if v == 0.0 {
                    taps = Some(0);
                    "DFE off".to_string()
                } else {
                    "DFE on".to_string()
                }
            } else if has(&["ctle"]) && has(&["freq", "ghz", "fp", "pole", "peak_f"]) {
                let ghz = if v > 1e6 { v / 1e9 } else { v };
                eq.ctle_ghz = ghz;
                format!("CTLE at {ghz} GHz")
            } else if has(&["ctle"]) && has(&["db", "boost", "peak", "gain"]) {
                // A DC gain given negative is the peaking.
                eq.ctle_db = v.abs();
                format!("CTLE {} dB", v.abs())
            } else if (has(&["tx", "ffe", "tap", "c_"]) || n.starts_with('c'))
                && has(&["pre", "m1", "c_1", "cm1", "minus1"])
                && v.abs() < 1.0
            {
                eq.pre = -v.abs();
                format!("pre tap {}", -v.abs())
            } else if (has(&["tx", "ffe", "tap", "c_"]) || n.starts_with('c'))
                && has(&["post", "p1", "c1", "cp1", "plus1"])
                && v.abs() < 1.0
            {
                eq.post = -v.abs();
                format!("post tap {}", -v.abs())
            } else {
                notes.push(format!("{} = {v}: not one Trace knows, left out", p.name));
                continue;
            };
            notes.push(format!("{} = {v}: {set}", p.name));
        }
        if let Some(t) = taps {
            eq.dfe = t;
        }
        if eq.pre.abs() + eq.post.abs() >= 1.0 {
            notes.push("the taps add to 1 or more: kept as they were".into());
            eq.pre = base.pre;
            eq.post = base.post;
        }
        (eq, notes)
    }
}

/// The `.ami` files an IBIS file's [Algorithmic Model] sections name
/// (the last word of each Executable line), as written.
pub fn ami_files(ibs: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in ibs.lines() {
        let t = line.trim();
        let low = t.to_ascii_lowercase();
        if low.starts_with("[algorithmic model]") {
            inside = true;
            continue;
        }
        if low.starts_with("[end algorithmic model]") || (low.starts_with('[') && inside) {
            inside = false;
            continue;
        }
        if inside && low.starts_with("executable") {
            if let Some(f) = t.split_whitespace().last() {
                if f.to_ascii_lowercase().ends_with(".ami") && !out.contains(&f.to_string()) {
                    out.push(f.to_string());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RX: &str = r#"
| A receiver, as vendors write them.
(my_rx
    (Reserved_Parameters
        (AMI_Version (Usage Info) (Type String) (Value "7.0"))
        (Init_Returns_Impulse (Usage Info) (Type Boolean) (Value True))
        (GetWave_Exists (Usage Info) (Type Boolean) (Value True))
    )
    (Model_Specific
        (ctle_boost_db (Usage In) (Type Float) (Range 6.0 0.0 12.0))
        (CTLE_freq (Usage In) (Type Float) (Format Value 5e9))
        (dfe_num_taps (Usage In) (Type Integer) (List 4 2 4 6) (Default 4))
        (dfe_tap_limit (Usage In) (Type Float) (Value 0.3))
        (vendor_cdr (Usage In) (Type Integer) (Value 2))
        (Mode (Usage In) (Type String) (Value "adaptive"))
    )
)
"#;

    #[test]
    fn reads_the_tree_and_takes_what_it_knows() {
        let m = AmiModel::read(RX).unwrap();
        assert_eq!(m.name, "my_rx");
        assert_eq!(m.params.len(), 9);
        assert!(m.param("AMI_Version").unwrap().reserved);
        assert_eq!(m.param("ctle_boost_db").unwrap().number(), Some(6.0));
        assert_eq!(m.param("dfe_num_taps").unwrap().number(), Some(4.0));
        let (eq, notes) = m.equaliser(Equaliser::default());
        assert_eq!(eq.ctle_db, 6.0);
        assert!((eq.ctle_ghz - 5.0).abs() < 1e-9);
        assert_eq!(eq.dfe, 4);
        assert_eq!(eq.dfe_limit, 0.3);
        assert!(notes
            .iter()
            .any(|n| n.starts_with("vendor_cdr") && n.contains("left out")));
        assert!(notes
            .iter()
            .any(|n| n.starts_with("Mode") && n.contains("left out")));
    }

    #[test]
    fn transmit_taps_and_the_ibis_file_s_executables() {
        let tx = "(tx (Model_Specific (tx_tap_pre (Usage In) (Type Float) (Value -0.05)) \
                  (tx_tap_post (Usage In) (Type Float) (Value -0.15))))";
        let (eq, _) = AmiModel::read(tx).unwrap().equaliser(Equaliser::default());
        assert_eq!((eq.pre, eq.post), (-0.05, -0.15));
        let ibs =
            "[Model] x\n[Algorithmic Model]\nExecutable Windows_VisualStudio_64 rx.dll rx.ami\n\
                   Executable Linux_gcc_64 rx.so rx.ami\n[End Algorithmic Model]\n";
        assert_eq!(ami_files(ibs), vec!["rx.ami".to_string()]);
        assert!(parse("(a (b)").is_err());
    }
}
