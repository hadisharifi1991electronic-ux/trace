//! What a `.kicad_pro` project says of its board: net classes and limits.

use crate::items::plain;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

/// Sizes in mm.
#[derive(Clone, Debug, Default)]
pub struct Class {
    pub name: String,
    pub clearance: Option<f64>,
    pub track: Option<f64>,
    pub via: Option<f64>,
    pub drill: Option<f64>,
    pub pair_gap: Option<f64>,
    pub pair_track: Option<f64>,
    pub priority: i64,
}

/// The least the board may have (mm).
#[derive(Clone, Debug, Default)]
pub struct Least {
    pub clearance: Option<f64>,
    pub track: Option<f64>,
    pub via: Option<f64>,
    pub drill: Option<f64>,
    pub holes: Option<f64>,
    /// Copper to the edge of another net's hole.
    pub hole: Option<f64>,
    pub ring: Option<f64>,
    pub edge: Option<f64>,
    pub silk: Option<f64>,
    /// Whether the project was there to say.
    pub known: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Project {
    /// First the ones that win.
    pub classes: Vec<Class>,
    pub least: Least,
    /// Classes given to nets by name.
    pub assigned: HashMap<String, Vec<String>>,
    /// Pattern and class.
    pub patterns: Vec<(String, String)>,
    /// Checks the project has switched off, by KiCad's name.
    pub ignored: Vec<String>,
}

impl Project {
    pub fn read(text: &str) -> Project {
        let mut out = Project::default();
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return out;
        };
        let num = |v: &Value, k: &str| v[k].as_f64().filter(|x| x.is_finite() && *x >= 0.0);
        let set = &v["net_settings"];
        for c in set["classes"].as_array().into_iter().flatten() {
            let Some(name) = c["name"].as_str() else {
                continue;
            };
            out.classes.push(Class {
                name: name.to_string(),
                clearance: num(c, "clearance"),
                track: num(c, "track_width"),
                via: num(c, "via_diameter"),
                drill: num(c, "via_drill"),
                pair_gap: num(c, "diff_pair_gap"),
                pair_track: num(c, "diff_pair_width"),
                priority: if name == "Default" {
                    i64::MAX
                } else {
                    c["priority"].as_i64().unwrap_or(0)
                },
            });
            // KiCad 6 listed the nets in the class.
            for n in c["nets"].as_array().into_iter().flatten() {
                if let Some(n) = n.as_str() {
                    out.assign(n, name);
                }
            }
        }
        out.classes.sort_by_key(|c| c.priority);
        for (net, c) in set["netclass_assignments"]
            .as_object()
            .into_iter()
            .flatten()
        {
            match c {
                Value::String(c) => out.assign(net, c),
                Value::Array(a) => {
                    for c in a.iter().filter_map(Value::as_str) {
                        out.assign(net, c);
                    }
                }
                _ => {}
            }
        }
        for p in set["netclass_patterns"].as_array().into_iter().flatten() {
            if let (Some(k), Some(c)) = (p["pattern"].as_str(), p["netclass"].as_str()) {
                out.patterns.push((plain(k), c.to_string()));
            }
        }
        let set = &v["board"]["design_settings"];
        for (k, s) in set["rule_severities"].as_object().into_iter().flatten() {
            if s.as_str() == Some("ignore") {
                out.ignored.push(k.clone());
            }
        }
        let r = &set["rules"];
        out.least = Least {
            clearance: num(r, "min_clearance"),
            track: num(r, "min_track_width"),
            via: num(r, "min_via_diameter"),
            drill: num(r, "min_through_hole_diameter"),
            holes: num(r, "min_hole_to_hole"),
            hole: num(r, "min_hole_clearance"),
            ring: num(r, "min_via_annular_width"),
            edge: num(r, "min_copper_edge_clearance"),
            silk: num(r, "min_silk_clearance"),
            known: true,
        };
        out
    }

    fn assign(&mut self, net: &str, class: &str) {
        self.assigned
            .entry(plain(net))
            .or_default()
            .push(class.to_string());
    }

    /// The nets of each class: a net is put in the first of its classes.
    pub fn sort_nets(&self, nets: &[String]) -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // A pattern may be of either kind, as KiCad tries both.
        let patterns: Vec<(&str, Option<regex::Regex>, &str)> = (self.patterns.iter())
            .map(|(p, c)| {
                (
                    p.as_str(),
                    regex::Regex::new(&format!("^(?:{p})$")).ok(),
                    c.as_str(),
                )
            })
            .collect();
        for net in nets {
            let own = self.assigned.get(net);
            let is = |c: &Class| {
                own.is_some_and(|o| o.contains(&c.name))
                    || patterns.iter().any(|(p, re, k)| {
                        *k == c.name
                            && (like(p.as_bytes(), net.as_bytes())
                                || re.as_ref().is_some_and(|r| r.is_match(net)))
                    })
            };
            if let Some(c) = self.classes.iter().find(|c| c.name != "Default" && is(c)) {
                out.entry(c.name.clone()).or_default().push(net.clone());
            }
        }
        out
    }
}

/// Whether `text` fits a pattern with `*` and `?`.
fn like(p: &[u8], text: &[u8]) -> bool {
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < text.len() {
        match p.get(i) {
            Some(b'*') => {
                star = Some((i, j));
                i += 1;
            }
            Some(&c) if c == b'?' || c == text[j] => {
                i += 1;
                j += 1;
            }
            _ => match star {
                Some((s, at)) => {
                    star = Some((s, at + 1));
                    i = s + 1;
                    j = at + 1;
                }
                None => return false,
            },
        }
    }
    p[i..].iter().all(|c| *c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_and_assignments_put_nets_in_classes() {
        assert!(like(b"/USB*", b"/USB_D+") && like(b"*D?", b"/USB_D+") && !like(b"D?", b"D"));
        assert!(like(b"*a*b*", b"xxaxxbxx") && !like(b"*a*b", b"ab x"));
        let p = Project::read(
            r#"{"net_settings":{"classes":[{"name":"Default","clearance":0.2,"track_width":0.25},
            {"name":"HV","priority":0,"clearance":1.0},{"name":"USB","priority":1}],
            "netclass_assignments":{"/MAINS":["HV"]},
            "netclass_patterns":[{"netclass":"USB","pattern":"/USB*"},
            {"netclass":"HV","pattern":"io\\d+"},{"netclass":"HV","pattern":"+?V"}]},
            "board":{"design_settings":{"rules":{"min_track_width":0.1}}}}"#,
        );
        let nets: Vec<String> = ["/MAINS", "/USB_D+", "GND", "io12", "io"]
            .map(String::from)
            .to_vec();
        let c = p.sort_nets(&nets);
        assert_eq!(c["HV"], ["/MAINS", "io12"]);
        assert_eq!(c["USB"], ["/USB_D+"]);
        assert_eq!(p.classes.last().unwrap().name, "Default");
        assert_eq!(p.least.track, Some(0.1));
        assert!(Project::read("not json").classes.is_empty());
    }
}
