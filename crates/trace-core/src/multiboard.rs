//! Multi-board projects (Altium's MbsDoc): boards that make one product,
//! where each sits in the assembly, and which connectors mate. The check
//! compares the nets on each mated pair of pins; the system netlist joins
//! the boards' nets through the connectors. Saved as `.tracemb` (JSON);
//! board paths are relative to that file.

use crate::Board;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const EXT: &str = "tracemb";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MultiBoard {
    pub name: String,
    pub modules: Vec<Module>,
    #[serde(default)]
    pub links: Vec<Link>,
}

/// One board in the assembly: its file, a short name, where its origin
/// sits (mm) and how it is turned (degrees about z, then upside down).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Module {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub at: [f64; 3],
    #[serde(default)]
    pub rotation_deg: f64,
    #[serde(default)]
    pub flipped: bool,
}

/// Two connectors that mate: (module index, designator) each, and how
/// their pins meet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub a: (usize, String),
    pub b: (usize, String),
    #[serde(default)]
    pub pins: PinMap,
    /// A cable or flex: the same pin maps, the boards need not touch.
    #[serde(default)]
    pub cable: bool,
}

/// How pin numbers meet across a mated pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinMap {
    /// Pin n meets pin n.
    #[default]
    Direct,
    /// Pin n meets pin N+1-n (a connector turned end for end).
    Reverse,
    /// Rows swap: 1 meets 2, 3 meets 4... (a two-row header mated face to
    /// face).
    RowSwap,
}

impl PinMap {
    pub const ALL: [PinMap; 3] = [PinMap::Direct, PinMap::Reverse, PinMap::RowSwap];

    pub fn label(self) -> &'static str {
        match self {
            PinMap::Direct => "1 to 1",
            PinMap::Reverse => "1 to N",
            PinMap::RowSwap => "rows swap (1 to 2)",
        }
    }

    /// The pin a pin named `p` meets, of `n` numbered pins.
    pub fn other(self, p: &str, n: usize) -> Option<String> {
        let k: usize = p.trim().parse().ok()?;
        let m = match self {
            PinMap::Direct => k,
            PinMap::Reverse => (n + 1).checked_sub(k)?,
            PinMap::RowSwap => {
                if k % 2 == 1 {
                    k + 1
                } else {
                    k - 1
                }
            }
        };
        (m >= 1).then(|| m.to_string())
    }
}

/// A finding of the check.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub error: bool,
    pub link: usize,
    pub text: String,
}

/// Each pad name of part `designator` with its net name ("" for none).
fn pins(board: &Board, designator: &str) -> Option<BTreeMap<String, String>> {
    let c = board
        .components
        .iter()
        .position(|c| c.designator.eq_ignore_ascii_case(designator))?;
    let mut out = BTreeMap::new();
    for p in &board.geometry.pads {
        if p.component == Some(c as u32) && !p.name.is_empty() {
            // Single-pin nets named "unconnected-..." are no net.
            let net = p
                .net
                .and_then(|n| board.nets.get(n as usize))
                .map(|n| n.name.clone())
                .filter(|n| !n.starts_with("unconnected-"))
                .unwrap_or_default();
            out.entry(p.name.clone()).or_insert(net);
        }
    }
    Some(out)
}

/// Nets that mean the same however each board names them.
fn same(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.trim_start_matches(['/', '\\'])
            .chars()
            .filter(|c| !matches!(c, '_' | '-' | ' ' | '+'))
            .collect::<String>()
            .to_ascii_uppercase()
    };
    norm(a) == norm(b)
}

impl MultiBoard {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<MultiBoard, String> {
        serde_json::from_str(text).map_err(|e| format!("not a multi-board project: {e}"))
    }

    /// The links' pins: (link, pin on a, pin on b, net on a, net on b).
    #[allow(clippy::type_complexity)]
    fn mated(
        &self,
        boards: &[Option<&Board>],
    ) -> (Vec<(usize, String, String, String, String)>, Vec<Issue>) {
        let mut out = Vec::new();
        let mut issues = Vec::new();
        for (li, l) in self.links.iter().enumerate() {
            let side = |(m, d): &(usize, String)| -> Result<BTreeMap<String, String>, String> {
                let name = self.modules.get(*m).map_or("?", |m| m.name.as_str());
                let b = boards
                    .get(*m)
                    .copied()
                    .flatten()
                    .ok_or(format!("board {name} could not be read"))?;
                pins(b, d).ok_or(format!("{name} has no part {d}"))
            };
            let (pa, pb) = match (side(&l.a), side(&l.b)) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => {
                    issues.push(Issue {
                        error: true,
                        link: li,
                        text: e,
                    });
                    continue;
                }
            };
            if pa.len() != pb.len() {
                issues.push(Issue {
                    error: true,
                    link: li,
                    text: format!(
                        "{} has {} pins, {} has {}",
                        l.a.1,
                        pa.len(),
                        l.b.1,
                        pb.len()
                    ),
                });
            }
            for (p, na) in &pa {
                let Some(q) = l.pins.other(p, pa.len().max(pb.len())) else {
                    if pb.contains_key(p) {
                        out.push((li, p.clone(), p.clone(), na.clone(), pb[p].clone()));
                    }
                    continue;
                };
                match pb.get(&q) {
                    Some(nb) => out.push((li, p.clone(), q, na.clone(), nb.clone())),
                    None => issues.push(Issue {
                        error: true,
                        link: li,
                        text: format!("{}.{p} meets {}.{q}, which has no such pin", l.a.1, l.b.1),
                    }),
                }
            }
        }
        (out, issues)
    }

    /// Checks every link: pins on a net meeting pins on none, and nets
    /// whose names differ across a mated pair (a warning: names may
    /// differ on purpose).
    pub fn check(&self, boards: &[Option<&Board>]) -> Vec<Issue> {
        let (mated, mut issues) = self.mated(boards);
        for (li, p, q, na, nb) in mated {
            let l = &self.links[li];
            let (ma, mb) = (&self.modules[l.a.0].name, &self.modules[l.b.0].name);
            match (na.is_empty(), nb.is_empty()) {
                (true, true) => {}
                (false, true) | (true, false) => issues.push(Issue {
                    error: true,
                    link: li,
                    text: format!(
                        "{ma}:{}.{p} ({}) meets {mb}:{}.{q} ({})",
                        l.a.1,
                        if na.is_empty() { "no net" } else { &na },
                        l.b.1,
                        if nb.is_empty() { "no net" } else { &nb },
                    ),
                }),
                (false, false) if !same(&na, &nb) => issues.push(Issue {
                    error: false,
                    link: li,
                    text: format!("{ma}:{}.{p} is {na}, {mb}:{}.{q} is {nb}", l.a.1, l.b.1),
                }),
                _ => {}
            }
        }
        issues
    }

    /// The system's nets: the boards' nets joined through the links, each
    /// as its members (module name, net name), with more than one board.
    pub fn system_nets(&self, boards: &[Option<&Board>]) -> Vec<Vec<(String, String)>> {
        let (mated, _) = self.mated(boards);
        let mut id: BTreeMap<(usize, String), usize> = BTreeMap::new();
        let mut parent: Vec<usize> = Vec::new();
        let mut key = |k: (usize, String), parent: &mut Vec<usize>| {
            *id.entry(k).or_insert_with(|| {
                parent.push(parent.len());
                parent.len() - 1
            })
        };
        fn root(p: &mut [usize], mut i: usize) -> usize {
            while p[i] != i {
                p[i] = p[p[i]];
                i = p[i];
            }
            i
        }
        for (li, _, _, na, nb) in &mated {
            if na.is_empty() || nb.is_empty() {
                continue;
            }
            let l = &self.links[*li];
            let a = key((l.a.0, na.clone()), &mut parent);
            let b = key((l.b.0, nb.clone()), &mut parent);
            let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
            if ra != rb {
                parent[ra] = rb;
            }
        }
        let mut groups: BTreeMap<usize, Vec<(String, String)>> = BTreeMap::new();
        for ((m, net), i) in &id {
            let r = root(&mut parent, *i);
            let name = self
                .modules
                .get(*m)
                .map_or("?".to_string(), |m| m.name.clone());
            groups.entry(r).or_default().push((name, net.clone()));
        }
        let mut v: Vec<Vec<(String, String)>> =
            groups.into_values().filter(|g| g.len() > 1).collect();
        for g in &mut v {
            g.sort();
            g.dedup();
        }
        v.sort();
        v
    }
}

/// Is this part a connector (J, P, X, CN, CON...)?
fn connector(designator: &str) -> bool {
    let p: String = designator
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase();
    matches!(p.as_str(), "J" | "P" | "CN" | "CON" | "XS" | "XP")
}

/// Guesses the links between boards: connectors with the same number of
/// pins whose nets match on most of their connected pins (under some pin
/// map), best first, each connector used once.
pub fn guess_links(boards: &[Option<&Board>]) -> Vec<Link> {
    let mut found: Vec<(usize, Link)> = Vec::new();
    let conns: Vec<Vec<(String, BTreeMap<String, String>)>> = boards
        .iter()
        .map(|b| {
            b.map(|b| {
                b.components
                    .iter()
                    .filter(|c| connector(&c.designator))
                    .filter_map(|c| pins(b, &c.designator).map(|p| (c.designator.clone(), p)))
                    .filter(|(_, p)| p.len() >= 2)
                    .collect()
            })
            .unwrap_or_default()
        })
        .collect();
    for ma in 0..conns.len() {
        for mb in ma + 1..conns.len() {
            for (da, pa) in &conns[ma] {
                for (db, pb) in &conns[mb] {
                    if pa.len() != pb.len() {
                        continue;
                    }
                    let used = pa.values().filter(|n| !n.is_empty()).count();
                    for map in PinMap::ALL {
                        let score = pa
                            .iter()
                            .filter(|(p, na)| {
                                !na.is_empty()
                                    && map
                                        .other(p, pa.len())
                                        .and_then(|q| pb.get(&q))
                                        .is_some_and(|nb| same(na, nb))
                            })
                            .count();
                        if score >= 2 && score * 2 >= used {
                            found.push((
                                score,
                                Link {
                                    a: (ma, da.clone()),
                                    b: (mb, db.clone()),
                                    pins: map,
                                    cable: false,
                                },
                            ));
                        }
                    }
                }
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut taken = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (_, l) in found {
        if taken.contains(&l.a) || taken.contains(&l.b) {
            continue;
        }
        taken.insert(l.a.clone());
        taken.insert(l.b.clone());
        out.push(l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn board(conn: &str, nets: &[(&str, &str)]) -> Board {
        let mut b = Board::default();
        b.components.push(Component {
            designator: conn.into(),
            footprint: "HDR".into(),
            library_ref: None,
            x: Length(0),
            y: Length(0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        for (pin, net) in nets {
            let n = if net.is_empty() {
                None
            } else {
                b.nets.push(Net {
                    name: (*net).into(),
                    pieces: 1,
                    ..Default::default()
                });
                Some(b.nets.len() as u32 - 1)
            };
            b.geometry.pads.push(Pad {
                layer: LayerRef::Copper(0),
                net: n,
                component: Some(0),
                name: (*pin).into(),
                at: Point::mil(0.0, 0.0),
                size_x: Length::from_mil(40.0),
                size_y: Length::from_mil(40.0),
                hole: Length::from_mil(30.0),
                shape: PadShape::Round,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
        }
        b
    }

    #[test]
    fn mated_pins_are_checked_and_nets_joined() {
        let main = board(
            "J1",
            &[("1", "GND"), ("2", "SDA"), ("3", "SCL"), ("4", "3V3")],
        );
        let daughter = board(
            "P1",
            &[("1", "GND"), ("2", "I2C_SDA"), ("3", ""), ("4", "+3V3")],
        );
        let mut mb = MultiBoard {
            name: "Sys".into(),
            modules: vec![
                Module {
                    name: "Main".into(),
                    path: "main.tracepcb".into(),
                    at: [0.0; 3],
                    rotation_deg: 0.0,
                    flipped: false,
                },
                Module {
                    name: "Sensor".into(),
                    path: "sensor.tracepcb".into(),
                    at: [0.0, 0.0, 11.0],
                    rotation_deg: 0.0,
                    flipped: true,
                },
            ],
            links: vec![Link {
                a: (0, "J1".into()),
                b: (1, "P1".into()),
                pins: PinMap::Direct,
                cable: false,
            }],
        };
        let boards = [Some(&main), Some(&daughter)];
        let issues = mb.check(&boards);
        // SCL meets no net (error); SDA vs I2C_SDA differ in name (a
        // warning); 3V3 and +3V3 are taken as one.
        assert_eq!(issues.iter().filter(|i| i.error).count(), 1, "{issues:?}");
        assert!(issues.iter().any(|i| i.error && i.text.contains("SCL")));
        assert_eq!(issues.iter().filter(|i| !i.error).count(), 1);
        let nets = mb.system_nets(&boards);
        assert_eq!(nets.len(), 3);
        assert!(nets.contains(&vec![
            ("Main".to_string(), "GND".to_string()),
            ("Sensor".to_string(), "GND".to_string())
        ]));
        // Reversed, pin 1 meets pin 4: GND meets +3V3, a warning.
        mb.links[0].pins = PinMap::Reverse;
        let issues = mb.check(&boards);
        assert!(issues
            .iter()
            .any(|i| i.text.contains("GND") && i.text.contains("+3V3")));
        assert_eq!(PinMap::RowSwap.other("3", 4).as_deref(), Some("4"));
        assert_eq!(PinMap::Reverse.other("1", 10).as_deref(), Some("10"));
        // A missing board or part is an error, not a panic.
        assert!(mb.check(&[Some(&main), None]).iter().any(|i| i.error));
        let back = MultiBoard::from_json(&mb.to_json()).unwrap();
        assert_eq!(back, mb);
        // The link is found from the names that match.
        let g = guess_links(&boards);
        assert_eq!(g.len(), 1);
        assert_eq!(
            (g[0].a.1.as_str(), g[0].b.1.as_str(), g[0].pins),
            ("J1", "P1", PinMap::Direct)
        );
    }
}
