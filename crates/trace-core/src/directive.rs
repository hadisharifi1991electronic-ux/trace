//! Schematic directives that set PCB rules, as Altium's Parameter Set
//! directives do: placed on a wire, a directive puts its net in a net
//! class and gives it routing rules (impedance, width, gap, clearance,
//! length). Update PCB turns them into net classes and design rules.

use crate::units::Length;
use crate::{NetClass, Rule};
use std::collections::BTreeMap;

/// The parameters a directive may carry, as Trace names them, with what
/// each one is and an example value.
pub const PARAMS: &[(&str, &str, &str)] = &[
    ("Impedance", "Single-ended impedance (ohm)", "50"),
    ("DiffImpedance", "Differential impedance (ohm)", "100"),
    ("Width", "Track width", "8mil"),
    ("Gap", "Differential pair gap", "6mil"),
    ("Clearance", "Clearance to other copper", "8mil"),
    ("MaxLength", "Longest routed length", "2000mil"),
];

/// What a directive asks of its net's routing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wants {
    pub impedance: Option<f64>,
    pub diff_impedance: Option<f64>,
    /// Lengths in mil.
    pub width: Option<f64>,
    pub gap: Option<f64>,
    pub clearance: Option<f64>,
    pub max_length: Option<f64>,
    /// Altium PCB rules carried whole (a `Rule` parameter written as
    /// `RULEKIND=Width|MINLIMIT=8mil|...`): kind and parameters.
    pub altium: Vec<(String, BTreeMap<String, String>)>,
}

fn ohms(v: &str) -> Option<f64> {
    v.trim()
        .trim_end_matches(|c: char| c.is_alphabetic() || c == 'Ω')
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|z| *z > 0.0)
}

fn mils(v: &str) -> Option<f64> {
    Length::parse(v).map(Length::mil).filter(|m| *m > 0.0)
}

impl Wants {
    /// Reads a directive's parameters; names are matched loosely
    /// (`Z0`, `Zdiff`, `Trace Width` and the like), unknown ones ignored.
    pub fn read(params: &[(String, String)]) -> Wants {
        let mut w = Wants::default();
        for (name, value) in params {
            let key: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_uppercase();
            match key.as_str() {
                "IMPEDANCE" | "Z" | "Z0" | "ZO" | "SEIMPEDANCE" => w.impedance = ohms(value),
                "DIFFIMPEDANCE" | "DIFFERENTIALIMPEDANCE" | "ZDIFF" | "ZD" => {
                    w.diff_impedance = ohms(value)
                }
                "WIDTH" | "TRACEWIDTH" | "TRACKWIDTH" => w.width = mils(value),
                "GAP" | "DIFFGAP" | "PAIRGAP" => w.gap = mils(value),
                "CLEARANCE" => w.clearance = mils(value),
                "MAXLENGTH" | "LENGTH" => w.max_length = mils(value),
                "RULE" => {
                    let mut p: BTreeMap<String, String> = value
                        .split('|')
                        .filter_map(|kv| kv.split_once('='))
                        .map(|(k, v)| (k.trim().to_ascii_uppercase(), v.trim().to_string()))
                        .collect();
                    if let Some(kind) = p.remove("RULEKIND").filter(|k| !k.is_empty()) {
                        for k in ["SELECTION", "LAYER", "LOCKED", "NAME", "SCOPE1EXPRESSION"] {
                            p.remove(k);
                        }
                        w.altium.push((kind, p));
                    }
                }
                _ => {}
            }
        }
        w
    }

    pub fn is_empty(&self) -> bool {
        *self == Wants::default()
    }

    /// The rules this asks for, each (kind, parameters), without scope.
    pub fn rules(&self) -> Vec<(String, BTreeMap<String, String>)> {
        let fm = crate::rules::fmt_mil;
        let mut out = Vec::new();
        let mut put = |kind: &str, p: Vec<(&str, String)>| {
            let p: BTreeMap<String, String> = p.into_iter().map(|(k, v)| (k.into(), v)).collect();
            out.push((kind.to_string(), p));
        };
        if self.impedance.is_some() || self.width.is_some() {
            let mut p = Vec::new();
            if let Some(w) = self.width {
                p.extend([
                    ("MINLIMIT", fm(w)),
                    ("PREFEREDWIDTH", fm(w)),
                    ("MAXLIMIT", fm(w)),
                ]);
            }
            match self.impedance {
                Some(z) => p.extend([
                    ("IMPEDANCEPROFILEDRIVEN", "TRUE".to_string()),
                    ("FAVIMP", format!("{z}")),
                ]),
                None => p.push(("IMPEDANCEPROFILEDRIVEN", "FALSE".to_string())),
            }
            put("Width", p);
        }
        if self.diff_impedance.is_some() || self.gap.is_some() {
            let mut p = Vec::new();
            if let Some(g) = self.gap {
                p.extend([
                    ("MINLIMIT", fm(g)),
                    ("MOSTFREQGAP", fm(g)),
                    ("MAXLIMIT", fm(g)),
                ]);
            }
            match self.diff_impedance {
                Some(z) => p.extend([
                    ("IMPEDANCEPROFILEDRIVEN", "TRUE".to_string()),
                    ("IMPEDANCEPROFILEVALUE", format!("{z}")),
                ]),
                None => p.push(("IMPEDANCEPROFILEDRIVEN", "FALSE".to_string())),
            }
            put("DiffPairsRouting", p);
        }
        if let Some(c) = self.clearance {
            put(
                "Clearance",
                vec![("GAP", fm(c)), ("GENERICCLEARANCE", fm(c))],
            );
        }
        if let Some(l) = self.max_length {
            put(
                "Length",
                vec![("MINLIMIT", "0mil".to_string()), ("MAXLIMIT", fm(l))],
            );
        }
        for (kind, p) in &self.altium {
            out.push((kind.clone(), p.clone()));
        }
        out
    }
}

/// A directive as found on the sheets, with the board net it lands on.
#[derive(Clone, Debug, PartialEq)]
pub struct OnNet {
    pub net: String,
    /// The class it names; empty for none.
    pub class: String,
    pub params: Vec<(String, String)>,
}

/// A rule name made of `kind` and `base`, in letters, digits and `_`.
fn rule_name(kind: &str, base: &str) -> String {
    let b: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("{kind}_{b}")
}

/// What the directives change on the board: the net classes (members
/// added, never taken away) and the rules (made, or brought up to what the
/// directive says), with a line for each change. `None` where nothing
/// changes.
pub fn apply(
    classes: &[NetClass],
    rules: &[Rule],
    directives: &[OnNet],
) -> (Vec<String>, Option<Vec<NetClass>>, Option<Vec<Rule>>) {
    let mut said = Vec::new();
    let mut cls = classes.to_vec();
    for d in directives.iter().filter(|d| !d.class.trim().is_empty()) {
        let name = d.class.trim();
        let i = match cls.iter().position(|c| c.name.eq_ignore_ascii_case(name)) {
            Some(i) => i,
            None => {
                said.push(format!("Add net class {name}"));
                cls.push(NetClass {
                    name: name.to_string(),
                    members: Vec::new(),
                });
                cls.len() - 1
            }
        };
        if !cls[i]
            .members
            .iter()
            .any(|m| m.eq_ignore_ascii_case(&d.net))
        {
            said.push(format!("Add {} to net class {}", d.net, cls[i].name));
            cls[i].members.push(d.net.clone());
        }
    }
    // One set of rules per class (from its first directive that sets
    // any), else per net.
    let mut rs = rules.to_vec();
    let mut done: Vec<String> = Vec::new();
    for d in directives {
        let w = Wants::read(&d.params);
        if w.is_empty() {
            continue;
        }
        let class = d.class.trim();
        let (base, scope) = if class.is_empty() {
            (d.net.clone(), format!("InNet('{}')", d.net))
        } else {
            (class.to_string(), format!("InNetClass('{class}')"))
        };
        if done.iter().any(|b| b.eq_ignore_ascii_case(&base)) {
            continue;
        }
        done.push(base.clone());
        for (kind, params) in w.rules() {
            let name = rule_name(&kind, &base);
            let mut scopes = vec![scope.clone()];
            if kind.eq_ignore_ascii_case("Clearance") {
                scopes.push("All".into());
            }
            match rs.iter_mut().find(|r| r.name.eq_ignore_ascii_case(&name)) {
                Some(r) => {
                    let mut p = r.params.clone();
                    p.extend(params.clone());
                    if p != r.params || r.scope != scopes || !r.kind.eq_ignore_ascii_case(&kind) {
                        said.push(format!("Update rule {name} ({scope})"));
                        r.params = p;
                        r.scope = scopes;
                        r.kind = kind.clone();
                    }
                }
                None => {
                    // First among its kind, ahead of the board's defaults.
                    for r in rs.iter_mut().filter(|r| r.kind.eq_ignore_ascii_case(&kind)) {
                        r.priority += 1;
                    }
                    said.push(format!("Add rule {name} ({scope})"));
                    rs.push(Rule {
                        kind: kind.clone(),
                        name,
                        enabled: true,
                        priority: 1,
                        scope: scopes,
                        params,
                    });
                }
            }
        }
    }
    let cls_changed = cls.len() != classes.len()
        || cls
            .iter()
            .zip(classes)
            .any(|(a, b)| a.members != b.members || a.name != b.name);
    let rs_changed = rs != rules;
    (said, cls_changed.then_some(cls), rs_changed.then_some(rs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn reads_loose_names() {
        let w = Wants::read(&p(&[
            ("Z0", "50 ohm"),
            ("Zdiff", "100Ω"),
            ("Trace Width", "0.2mm"),
            ("Clearance", "8"),
            ("Note", "x"),
        ]));
        assert_eq!(w.impedance, Some(50.0));
        assert_eq!(w.diff_impedance, Some(100.0));
        assert!((w.width.unwrap() - 7.874).abs() < 0.01);
        assert_eq!(w.clearance, Some(8.0));
        let a = Wants::read(&p(&[("Rule", "RULEKIND=Width|MINLIMIT=5mil|NAME=x")]));
        assert_eq!(a.altium[0].0, "Width");
        assert_eq!(a.altium[0].1.get("MINLIMIT").unwrap(), "5mil");
        assert!(!a.altium[0].1.contains_key("NAME"));
    }

    #[test]
    fn classes_and_rules_follow_directives() {
        let d = vec![
            OnNet {
                net: "RX1_P".into(),
                class: "RF50".into(),
                params: p(&[("Impedance", "50"), ("Clearance", "10mil")]),
            },
            OnNet {
                net: "RX2_P".into(),
                class: "RF50".into(),
                params: p(&[("Impedance", "50"), ("Clearance", "10mil")]),
            },
            OnNet {
                net: "CLK".into(),
                class: String::new(),
                params: p(&[("MaxLength", "1000mil")]),
            },
        ];
        let old = vec![Rule {
            kind: "Width".into(),
            name: "Width".into(),
            enabled: true,
            priority: 1,
            scope: vec!["All".into()],
            params: BTreeMap::new(),
        }];
        let (said, cls, rs) = apply(&[], &old, &d);
        let cls = cls.unwrap();
        assert_eq!(cls[0].name, "RF50");
        assert_eq!(cls[0].members, ["RX1_P", "RX2_P"]);
        let rs = rs.unwrap();
        let w = rs.iter().find(|r| r.name == "Width_RF50").unwrap();
        assert_eq!(w.priority, 1);
        assert_eq!(w.scope, ["InNetClass('RF50')"]);
        assert_eq!(w.params["FAVIMP"], "50");
        assert_eq!(rs[0].priority, 2, "the default comes after");
        let c = rs.iter().find(|r| r.name == "Clearance_RF50").unwrap();
        assert_eq!(c.scope, ["InNetClass('RF50')", "All"]);
        let l = rs.iter().find(|r| r.name == "Length_CLK").unwrap();
        assert_eq!(l.scope, ["InNet('CLK')"]);
        assert!(said.iter().any(|s| s == "Add net class RF50"));
        // A second run changes nothing.
        let (said2, c2, r2) = apply(&cls, &rs, &d);
        assert!(said2.is_empty() && c2.is_none() && r2.is_none());
    }
}
