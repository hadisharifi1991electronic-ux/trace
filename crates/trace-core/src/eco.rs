//! Engineering change orders: carrying schematic edits over to the board.
//!
//! The sheets as they were read and as they are now are each turned into a
//! project net list. Only what the edits changed is carried over, so the
//! way sheets join (flat, by net name) need not match the source tool's
//! exactly: a net the edits left alone is never touched on the board.

use crate::edit::Edit;
use crate::footprint::{add_parts, parts_using, spots_beside, Footprint, NewPart};
use crate::hier::{self, Scope};
use crate::schematic::Drawing;
use crate::{Board, Net};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A pin as (designator, pin number), upper case.
pub type PinKey = (String, String);

fn key(d: &str, p: &str) -> PinKey {
    (d.trim().to_ascii_uppercase(), p.trim().to_ascii_uppercase())
}

/// A net of the whole project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectNet {
    pub name: Option<String>,
    pub pins: BTreeSet<PinKey>,
    /// Directives on it: the class each names and its parameters.
    pub directives: Vec<(String, Vec<(String, String)>)>,
}

/// The project's nets: each sheet's nets, joined across sheets by name
/// (net labels, power ports, ports and sheet entries alike).
pub fn netlist(sheets: &[&Drawing]) -> Vec<ProjectNet> {
    netlist_in(sheets, None, Scope::Automatic)
}

/// The project's nets, joined as the sheet hierarchy and `scope` say
/// ([`hier::join`]); without `names` every name joins across sheets.
pub fn netlist_in(sheets: &[&Drawing], names: Option<&[&str]>, scope: Scope) -> Vec<ProjectNet> {
    let j = hier::join(sheets, names, scope);
    let net_names = hier::net_names(sheets, &j);
    let mut out: Vec<Option<ProjectNet>> = vec![None; j.count];
    let mut order = Vec::new();
    for (ii, inst) in j.instances.iter().enumerate() {
        let d = sheets[inst.sheet];
        for (ni, n) in d.nets.iter().enumerate() {
            let pn = j.of[ii][ni];
            let pins: Vec<PinKey> = n
                .pins
                .iter()
                .filter_map(|&p| {
                    let pin = d.pins.get(p as usize)?;
                    let part = d.parts.get(pin.part as usize)?;
                    Some(key(&inst.designator(part.designator.trim()), &pin.number))
                })
                .collect();
            let dirs: Vec<(String, Vec<(String, String)>)> = n
                .tags
                .iter()
                .filter_map(|&t| d.tags.get(t as usize))
                .filter(|t| t.kind == crate::schematic::TagKind::Directive)
                .map(|t| (t.text.trim().to_string(), t.params.clone()))
                .collect();
            if pins.is_empty() && n.name.is_none() && dirs.is_empty() {
                continue;
            }
            let m = out[pn].get_or_insert_with(|| {
                order.push(pn);
                ProjectNet {
                    name: net_names[pn].clone(),
                    pins: BTreeSet::new(),
                    directives: Vec::new(),
                }
            });
            m.pins.extend(pins);
            for x in dirs {
                if !m.directives.contains(&x) {
                    m.directives.push(x);
                }
            }
        }
    }
    order.into_iter().filter_map(|i| out[i].take()).collect()
}

/// The kinds of net list file [`write_netlist`] writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetlistFormat {
    /// One line per net: its name, a tab, its pins as `part.pin`.
    Text,
    /// Protel/Altium `.NET`: `[` part, footprint, value `]` blocks, then
    /// `(` net name, `part-pin`... `)` blocks.
    Protel,
}

/// The project's net list as a file: nets joined as [`netlist_in`]
/// joins them; nets without a name are called `NetN`.
pub fn write_netlist(
    sheets: &[&crate::Sheet],
    names: Option<&[&str]>,
    scope: Scope,
    format: NetlistFormat,
) -> String {
    let drawings: Vec<&Drawing> = sheets.iter().map(|s| &s.drawing).collect();
    let nets = netlist_in(&drawings, names, scope);
    let mut unnamed = 0;
    let named: Vec<(String, &ProjectNet)> = nets
        .iter()
        .filter(|n| !n.pins.is_empty() || n.name.is_some())
        .map(|n| {
            let name = n.name.clone().unwrap_or_else(|| {
                unnamed += 1;
                format!("Net{unnamed}")
            });
            (name, n)
        })
        .collect();
    // Power flags (#FLG1) and other # symbols are not parts.
    let real = |n: &ProjectNet| -> Vec<(String, String)> {
        n.pins
            .iter()
            .filter(|(d, _)| !d.starts_with('#'))
            .cloned()
            .collect()
    };
    let mut out = String::new();
    match format {
        NetlistFormat::Text => {
            for (name, n) in &named {
                let pins: Vec<String> = real(n).iter().map(|(d, p)| format!("{d}.{p}")).collect();
                out += &format!("{name}\t{}\n", pins.join(" "));
            }
        }
        NetlistFormat::Protel => {
            // Parts once each (a multi-part component is one part).
            let j = hier::join(&drawings, names, scope);
            let mut parts: BTreeMap<String, (String, String)> = BTreeMap::new();
            for inst in &j.instances {
                let sheet = sheets[inst.sheet];
                for p in &sheet.drawing.parts {
                    let d = inst.designator(p.designator.trim());
                    if d.is_empty() || d.starts_with('#') {
                        continue;
                    }
                    let sym = sheet.symbols.get(p.symbol);
                    let fp = sym.map(|s| s.footprint.clone()).unwrap_or_default();
                    let val = sym
                        .and_then(|s| s.value.clone())
                        .or_else(|| sym.map(|s| s.library_ref.clone()))
                        .unwrap_or_default();
                    parts.entry(d.to_ascii_uppercase()).or_insert((fp, val));
                }
            }
            for (d, (fp, val)) in &parts {
                out += &format!("[\n{d}\n{fp}\n{val}\n\n\n\n]\n");
            }
            for (name, n) in &named {
                out += &format!("(\n{name}\n");
                for (d, p) in real(n) {
                    out += &format!("{d}-{p}\n");
                }
                out += ")\n";
            }
        }
    }
    out
}

/// One change the plan makes, for the person to read before applying.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A pin moves to another net (or to none, or to a new one).
    Pin {
        designator: String,
        pin: String,
        from: Option<String>,
        to: Option<String>,
        new_net: bool,
    },
    Rename {
        from: String,
        to: String,
    },
    /// A net takes the name its label now gives it.
    RenameNet {
        from: String,
        to: String,
    },
    /// A part on the sheets that the board does not have, and whose
    /// footprint is not to be found.
    NotOnBoard {
        designator: String,
        footprint: String,
    },
    /// A part on the sheets put on the board, beside it.
    AddPart {
        designator: String,
        footprint: String,
    },
    /// A part taken off the sheets: its footprint comes off the board
    /// (or stays, when `Sources::keep_removed`).
    Removed {
        designator: String,
        kept: bool,
    },
    /// Tracks, arcs and vias joined only to pads that all move to another
    /// net move with them.
    Copper {
        from: String,
        to: String,
        pins: Vec<String>,
        tracks: usize,
        vias: usize,
    },
    /// Copper that joins pads now on different nets: left on its net, a
    /// short for the design rule check to show.
    Split {
        net: String,
        nets: Vec<String>,
        pins: Vec<String>,
    },
    /// A net class or design rule a directive on the sheets asks for.
    Rules {
        text: String,
    },
}

impl Change {
    pub fn describe(&self) -> String {
        let net = |n: &Option<String>| n.clone().unwrap_or_else(|| "no net".into());
        match self {
            Change::Pin {
                designator,
                pin,
                from,
                to,
                new_net,
            } => format!(
                "{designator}-{pin}: moves from {} to {}{}",
                net(from),
                net(to),
                if *new_net { " (new net)" } else { "" }
            ),
            Change::Rename { from, to } => format!("Rename {from} to {to}"),
            Change::RenameNet { from, to } => format!("Rename net {from} to {to}"),
            Change::NotOnBoard {
                designator,
                footprint,
            } if footprint.is_empty() => {
                format!("{designator} is not on the board and has no footprint")
            }
            Change::NotOnBoard {
                designator,
                footprint,
            } => format!(
                "{designator} is not on the board: footprint {footprint} is not on the board or in the open library"
            ),
            Change::AddPart {
                designator,
                footprint,
            } => format!("Add {designator} ({footprint}) beside the board"),
            Change::Removed {
                designator,
                kept: true,
            } => format!("{designator} was removed from the sheets; its footprint stays"),
            Change::Removed { designator, .. } => {
                format!("Remove {designator} from the board (removed from the sheets)")
            }
            Change::Copper {
                from,
                to,
                pins,
                tracks,
                vias,
            } => {
                let what = match (*tracks, *vias) {
                    (t, 0) => format!("{t} track{}", if t == 1 { "" } else { "s" }),
                    (0, v) => format!("{v} via{}", if v == 1 { "" } else { "s" }),
                    (t, v) => format!(
                        "{t} track{} and {v} via{}",
                        if t == 1 { "" } else { "s" },
                        if v == 1 { "" } else { "s" }
                    ),
                };
                format!("Move {what} at {} from {from} to {to}", pins.join(", "))
            }
            Change::Split { net, nets, pins } => format!(
                "Copper of {net} at {} now joins {}: left on {net}, reroute it",
                pins.join(", "),
                nets.join(" and ")
            ),
            Change::Rules { text } => text.clone(),
        }
    }
}

/// What carrying the edits over does, and the board edits that do it, in
/// order, as one step.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub edits: Vec<Edit>,
}

/// What the sheets say about a part, for putting it on the board.
#[derive(Clone, Debug, Default)]
pub struct PartInfo {
    pub footprint: String,
    pub value: Option<String>,
    pub library_ref: String,
    pub sheet: String,
}

/// Where new parts come from: what the sheets say about each part (by
/// designator, upper case) and the footprints of an open library.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sources<'a> {
    pub parts: Option<&'a HashMap<String, PartInfo>>,
    pub library: &'a [Footprint],
    /// The sheets' names, before and after, and how they join; without
    /// them every name joins across sheets.
    pub hier: Option<Hier<'a>>,
    /// Parts taken off the sheets stay on the board.
    pub keep_removed: bool,
}

/// The sheet names that let sheet symbols be followed.
#[derive(Clone, Copy, Debug)]
pub struct Hier<'a> {
    pub before: &'a [&'a str],
    pub after: &'a [&'a str],
    pub scope: Scope,
}

impl Sources<'_> {
    /// The footprint `name`: from the library, else from a part on the
    /// board that uses it.
    fn footprint(&self, board: &Board, name: &str) -> Option<Footprint> {
        if name.is_empty() {
            return None;
        }
        if let Some(f) = self
            .library
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
        {
            return Some(f.clone());
        }
        let i = *parts_using(board, name).first()?;
        Footprint::from_part(board, i)
    }
}

/// Works out the board changes for sheets edited from `before` to
/// `after`. `renames` maps designators as now on the sheets to what they
/// were (and still are on the board).
pub fn plan(
    before: &[&Drawing],
    after: &[&Drawing],
    renames: &HashMap<String, String>,
    board: &Board,
) -> Plan {
    plan_with(before, after, renames, board, Sources::default())
}

/// As [`plan`], and parts new on the sheets are put on the board when
/// `sources` gives their footprint.
pub fn plan_with(
    before: &[&Drawing],
    after: &[&Drawing],
    renames: &HashMap<String, String>,
    board: &Board,
    sources: Sources,
) -> Plan {
    let (old, new) = match sources.hier {
        Some(h) => (
            netlist_in(before, Some(h.before), h.scope),
            netlist_in(after, Some(h.after), h.scope),
        ),
        None => (netlist(before), netlist(after)),
    };
    // A designator as on the board.
    let on_board = |k: &PinKey| -> PinKey {
        match renames.get(&k.0) {
            Some(o) => (o.to_ascii_uppercase(), k.1.clone()),
            None => k.clone(),
        }
    };
    // Board pads by pin, and each pin's board net.
    let mut pads: HashMap<PinKey, Vec<usize>> = HashMap::new();
    for (i, p) in board.geometry.pads.iter().enumerate() {
        if let Some(c) = p.component.and_then(|c| board.components.get(c as usize)) {
            pads.entry(key(&c.designator, &p.name)).or_default().push(i);
        }
    }
    let pad_net = |k: &PinKey| -> Option<u32> {
        pads.get(k)
            .and_then(|v| v.iter().find_map(|&i| board.geometry.pads[i].net))
    };
    let old_of: HashMap<&PinKey, usize> = old
        .iter()
        .enumerate()
        .flat_map(|(i, n)| n.pins.iter().map(move |k| (k, i)))
        .collect();
    // Each old net's board net: the one most of its pins are on.
    let board_of_old: Vec<Option<u32>> = old
        .iter()
        .map(|n| {
            let mut count: HashMap<u32, usize> = HashMap::new();
            for k in &n.pins {
                if let Some(b) = pad_net(&on_board(k)) {
                    *count.entry(b).or_default() += 1;
                }
            }
            count
                .into_iter()
                .max_by_key(|&(b, c)| (c, u32::MAX - b))
                .map(|(b, _)| b)
        })
        .collect();
    let by_name: HashMap<String, u32> = board
        .nets
        .iter()
        .enumerate()
        .map(|(i, n)| (n.name.to_ascii_uppercase(), i as u32))
        .collect();

    let mut nets = board.nets.clone();
    let mut claimed: HashSet<u32> = HashSet::new();
    let mut targets: Vec<Option<Option<u32>>> = vec![None; new.len()];
    // Nets the edits left as they were keep their board net.
    for (i, n) in new.iter().enumerate() {
        let olds: HashSet<usize> = n
            .pins
            .iter()
            .filter_map(|k| old_of.get(k).copied())
            .collect();
        if olds.len() == 1 {
            let o = *olds.iter().next().unwrap();
            if old[o].pins == n.pins && old[o].name == n.name {
                if let Some(b) = board_of_old[o] {
                    claimed.insert(b);
                }
                targets[i] = Some(None); // untouched
            }
        }
    }
    // The rest, biggest first, each takes a board net.
    let mut rest: Vec<usize> = (0..new.len()).filter(|&i| targets[i].is_none()).collect();
    rest.sort_by_key(|&i| std::cmp::Reverse(new[i].pins.len()));
    let mut changes = Vec::new();
    let mut moves: Vec<(usize, Option<u32>, Option<u32>)> = Vec::new();
    // The board net each pin of a changed net goes to.
    let mut pin_target: HashMap<PinKey, u32> = HashMap::new();
    let name_of =
        |nets: &[Net], n: Option<u32>| n.and_then(|n| nets.get(n as usize)).map(|n| n.name.clone());
    for i in rest {
        let n = &new[i];
        let mut new_net = false;
        let target: Option<u32> = if n.pins.len() < 2 && n.name.is_none() {
            // A pin left on its own is on no net.
            None
        } else if let Some(b) = n
            .name
            .as_ref()
            .and_then(|nm| by_name.get(&nm.to_ascii_uppercase()))
        {
            Some(*b)
        } else {
            // The board net of the old net giving the most pins.
            let mut count: HashMap<usize, usize> = HashMap::new();
            for k in &n.pins {
                if let Some(&o) = old_of.get(k) {
                    *count.entry(o).or_default() += 1;
                }
            }
            let mut by_size: Vec<(usize, usize)> = count.into_iter().collect();
            by_size.sort_by_key(|&(o, c)| (std::cmp::Reverse(c), o));
            let inherited = by_size
                .iter()
                .filter_map(|&(o, _)| board_of_old[o])
                .find(|b| !claimed.contains(b));
            match inherited {
                Some(b) => {
                    // A label that renames the net renames it on the board.
                    if let Some(name) = &n.name {
                        let old = &nets[b as usize].name;
                        if !old.eq_ignore_ascii_case(name) {
                            changes.push(Change::RenameNet {
                                from: old.clone(),
                                to: name.clone(),
                            });
                            nets[b as usize].name = name.clone();
                        }
                    }
                    Some(b)
                }
                None if n.pins.len() >= 2 || n.name.is_some() => {
                    let name = n.name.clone().unwrap_or_else(|| {
                        let (d, p) = n.pins.iter().next().cloned().unwrap_or_default();
                        format!("Net{d}_{p}")
                    });
                    nets.push(Net {
                        name,
                        ..Default::default()
                    });
                    new_net = true;
                    Some(nets.len() as u32 - 1)
                }
                None => None,
            }
        };
        if let Some(t) = target {
            claimed.insert(t);
        }
        for k in &n.pins {
            if let Some(t) = target {
                pin_target.insert(k.clone(), t);
            }
            let bk = on_board(k);
            let Some(list) = pads.get(&bk) else { continue };
            let from = pad_net(&bk);
            if from == target {
                continue;
            }
            for &p in list {
                moves.push((p, board.geometry.pads[p].net, target));
            }
            changes.push(Change::Pin {
                designator: k.0.clone(),
                pin: k.1.clone(),
                from: name_of(&board.nets, from),
                to: name_of(&nets, target),
                new_net,
            });
        }
    }

    // Copper follows its pads: a piece of copper whose pads all move to
    // one net moves with them; one whose pads now differ is reported.
    let pad_after: HashMap<usize, Option<u32>> = moves.iter().map(|&(p, _, t)| (p, t)).collect();
    let pin_name = |pi: usize| -> String {
        let p = &board.geometry.pads[pi];
        let d = p
            .component
            .and_then(|c| board.components.get(c as usize))
            .map(|c| c.designator.clone())
            .unwrap_or_default();
        format!("{d}-{}", p.name)
    };
    let mut copper_moves: Vec<(&crate::connectivity::Group, u32)> = Vec::new();
    let groups = if moves.is_empty() {
        Vec::new()
    } else {
        crate::connectivity::groups(board)
    };
    for g in &groups {
        if g.tracks.is_empty() && g.arcs.is_empty() && g.vias.is_empty() && g.bonds.is_empty() {
            continue;
        }
        if !g.pads.iter().any(|p| pad_after.contains_key(p)) {
            continue;
        }
        let after: BTreeSet<Option<u32>> = g
            .pads
            .iter()
            .map(|p| pad_after.get(p).copied().unwrap_or(Some(g.net)))
            .collect();
        let mut pins: Vec<String> = g
            .pads
            .iter()
            .filter(|p| pad_after.contains_key(p))
            .map(|&p| pin_name(p))
            .collect();
        pins.sort();
        pins.dedup();
        let from = board.nets[g.net as usize].name.clone();
        match after.iter().collect::<Vec<_>>()[..] {
            [Some(t)] => {
                changes.push(Change::Copper {
                    from,
                    to: name_of(&nets, Some(*t)).unwrap_or_default(),
                    pins,
                    tracks: g.tracks.len() + g.arcs.len(),
                    vias: g.vias.len(),
                });
                copper_moves.push((g, *t));
            }
            // Left on no net: the copper keeps its net.
            [None] => {}
            _ => changes.push(Change::Split {
                net: from,
                nets: after
                    .iter()
                    .map(|n| name_of(&nets, *n).unwrap_or_else(|| "no net".into()))
                    .collect(),
                pins,
            }),
        }
    }

    // Renames, and parts only on one side.
    let mut names = Vec::new();
    for (now, was) in renames {
        if now == was {
            continue;
        }
        if let Some(c) = board
            .components
            .iter()
            .position(|c| c.designator.eq_ignore_ascii_case(was))
        {
            names.push((c, board.components[c].designator.clone(), now.clone()));
            changes.push(Change::Rename {
                from: was.clone(),
                to: now.clone(),
            });
        }
    }
    let parts = |sheets: &[&Drawing]| -> BTreeSet<String> {
        sheets
            .iter()
            .flat_map(|d| d.parts.iter().map(|p| p.designator.to_ascii_uppercase()))
            .collect()
    };
    let (was, now) = (parts(before), parts(after));
    let board_parts: HashSet<String> = board
        .components
        .iter()
        .map(|c| c.designator.to_ascii_uppercase())
        .collect();
    // Designators as drawn (not upper case), for new parts' names.
    let drawn: HashMap<String, String> = after
        .iter()
        .flat_map(|d| d.parts.iter())
        .map(|p| (p.designator.to_ascii_uppercase(), p.designator.clone()))
        .collect();
    let mut adding: Vec<NewPart> = Vec::new();
    for d in now.difference(&was) {
        let as_board = renames
            .get(d)
            .map(|o| o.to_ascii_uppercase())
            .unwrap_or(d.clone());
        if board_parts.contains(&as_board) {
            continue;
        }
        let info = sources
            .parts
            .and_then(|m| m.get(d))
            .cloned()
            .unwrap_or_default();
        let Some(fp) = sources.footprint(board, &info.footprint) else {
            changes.push(Change::NotOnBoard {
                designator: d.clone(),
                footprint: info.footprint,
            });
            continue;
        };
        let name = drawn.get(d).cloned().unwrap_or(d.clone());
        let mut np = NewPart::new(&name, fp, [0.0, 0.0]);
        np.nets = pin_target
            .iter()
            .filter(|(k, _)| k.0 == *d)
            .map(|(k, &t)| (k.1.clone(), t))
            .collect();
        if let Some(v) = info.value.filter(|v| !v.is_empty()) {
            np.params = BTreeMap::from([("Comment".to_string(), v)]);
        }
        np.library_ref = (!info.library_ref.is_empty()).then_some(info.library_ref);
        np.sheet = (!info.sheet.is_empty()).then_some(info.sheet);
        changes.push(Change::AddPart {
            designator: name,
            footprint: np.footprint.name.clone(),
        });
        adding.push(np);
    }
    let renamed_from: HashSet<String> = renames.values().map(|v| v.to_ascii_uppercase()).collect();
    let mut removing: BTreeSet<usize> = BTreeSet::new();
    for d in was.difference(&now) {
        if !renamed_from.contains(d) && board_parts.contains(d) {
            changes.push(Change::Removed {
                designator: d.clone(),
                kept: sources.keep_removed,
            });
            if !sources.keep_removed {
                removing.extend(
                    board
                        .components
                        .iter()
                        .position(|c| c.designator.eq_ignore_ascii_case(d)),
                );
            }
        }
    }
    changes.sort_by_key(|c| match c {
        Change::Rename { .. } => 0,
        Change::RenameNet { .. } => 1,
        Change::AddPart { .. } => 2,
        Change::Removed { .. } => 3,
        Change::Pin { .. } => 4,
        _ => 5,
    });
    names.sort();
    let renamed_net = nets.iter().zip(&board.nets).any(|(a, b)| a.name != b.name);
    let mut edits = Vec::new();
    let renamed = names.clone();
    if !moves.is_empty() || !names.is_empty() || renamed_net || nets.len() != board.nets.len() {
        edits.push(Edit::Netlist {
            nets_before: board.nets.clone(),
            nets_after: nets,
            pads: moves,
            names,
        });
    }
    // Copper to its pads' new nets, in place (indices do not change).
    for (g, t) in &copper_moves {
        let g = *g;
        let geo = &board.geometry;
        for &i in &g.tracks {
            let old = geo.tracks[i].clone();
            let mut new = old.clone();
            new.net = Some(*t);
            edits.push(Edit::RemoveTrack {
                index: i,
                track: old,
            });
            edits.push(Edit::InsertTrack {
                index: i,
                track: new,
            });
        }
        for &i in &g.arcs {
            let old = geo.arcs[i].clone();
            let mut new = old.clone();
            new.net = Some(*t);
            edits.push(Edit::RemoveArc { index: i, arc: old });
            edits.push(Edit::InsertArc { index: i, arc: new });
        }
        for &i in &g.vias {
            let old = geo.vias[i].clone();
            let mut new = old.clone();
            new.net = Some(*t);
            edits.push(Edit::RemoveVia { index: i, via: old });
            edits.push(Edit::InsertVia { index: i, via: new });
        }
    }
    // Bond wires too, in one edit.
    let bonds: Vec<(usize, u32)> = copper_moves
        .iter()
        .flat_map(|(g, t)| g.bonds.iter().map(move |&i| (i, *t)))
        .collect();
    if !bonds.is_empty() {
        let before = crate::edit::Mechanical::of(board);
        let mut after = before.clone();
        for (i, t) in bonds {
            after.bonds[i].net = Some(t);
        }
        edits.push(Edit::Mechanical {
            before: Box::new(before),
            after: Box::new(after),
        });
    }
    if !renamed.is_empty() {
        // Their labels are written anew, on the nets as they are by now.
        let mut b = board.clone();
        crate::edit::apply_all(&mut b, &edits);
        edits.extend(crate::part_text::relabel(&b, &renamed));
    }
    if !adding.is_empty() {
        // New parts go in after the net list changes, beside the board.
        let mut b = board.clone();
        crate::edit::apply_all(&mut b, &edits);
        let sizes: Vec<[f64; 4]> = adding.iter().map(|p| p.footprint.bounds()).collect();
        for (p, at) in adding.iter_mut().zip(spots_beside(&b, &sizes)) {
            p.at = at;
        }
        edits.extend(add_parts(&b, &adding));
    }
    if !removing.is_empty() {
        // Parts come off last: taking one renumbers the parts after it.
        let mut b = board.clone();
        crate::edit::apply_all(&mut b, &edits);
        let sel = crate::select::Sel {
            parts: removing,
            ..Default::default()
        };
        edits.extend(crate::select::delete(&b, &sel));
    }
    // Directives: net classes and rules for the nets they sit on.
    let mut b = board.clone();
    crate::edit::apply_all(&mut b, &edits);
    let on = directives_on(&b, &new, &on_board);
    if !on.is_empty() {
        let (said, cls, rules) = crate::directive::apply(&b.net_classes, &b.rules, &on);
        changes.extend(said.into_iter().map(|text| Change::Rules { text }));
        if let Some(after) = cls {
            edits.push(Edit::Classes {
                before: b.net_classes.clone(),
                after,
            });
        }
        if let Some(after) = rules {
            edits.push(Edit::Rules {
                before: b.rules.clone(),
                after,
            });
        }
    }
    Plan { changes, edits }
}

/// Each directive on the sheets with the board net its sheet net is on:
/// the net of that name, else the one most of its pins' pads are on.
fn directives_on(
    board: &Board,
    nets: &[ProjectNet],
    on_board: &dyn Fn(&PinKey) -> PinKey,
) -> Vec<crate::directive::OnNet> {
    let mut pads: HashMap<PinKey, u32> = HashMap::new();
    for p in &board.geometry.pads {
        if let (Some(c), Some(n)) = (
            p.component.and_then(|c| board.components.get(c as usize)),
            p.net,
        ) {
            pads.insert(key(&c.designator, &p.name), n);
        }
    }
    let mut out = Vec::new();
    for n in nets.iter().filter(|n| !n.directives.is_empty()) {
        let named = n.name.as_ref().and_then(|nm| {
            board
                .nets
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(nm))
                .map(|b| b.name.clone())
        });
        let net = named.or_else(|| {
            let mut count: HashMap<u32, usize> = HashMap::new();
            for k in &n.pins {
                if let Some(&b) = pads.get(&on_board(k)) {
                    *count.entry(b).or_default() += 1;
                }
            }
            count
                .into_iter()
                .max_by_key(|&(b, c)| (c, u32::MAX - b))
                .and_then(|(b, _)| board.nets.get(b as usize))
                .map(|b| b.name.clone())
        });
        let Some(net) = net else { continue };
        for (class, params) in &n.directives {
            out.push(crate::directive::OnNet {
                net: net.clone(),
                class: class.clone(),
                params: params.clone(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::*;
    use crate::*;

    /// R1 and R2 side by side, each pin 1 wired to a GND label, pins 2 to
    /// their own nets.
    fn drawing() -> Drawing {
        let mut d = Drawing::default();
        for (k, x) in [0.0, 1000.0].into_iter().enumerate() {
            d.parts.push(SchPart {
                designator: format!("R{}", k + 1),
                symbol: 0,
                min: [x - 100.0, -50.0],
                max: [x + 100.0, 50.0],
                ..Default::default()
            });
            for (n, dx) in [(1, -200.0), (2, 200.0)] {
                d.pins.push(SchPin {
                    at: [x + dx, 0.0],
                    base: [x + dx / 2.0, 0.0],
                    part: k as u32,
                    name: String::new(),
                    number: n.to_string(),
                    ..Default::default()
                });
            }
        }
        d.add_label([-200.0, 0.0], "GND");
        d.add_label([800.0, 0.0], "GND");
        d.add_label([200.0, 0.0], "A");
        d.add_label([1200.0, 0.0], "B");
        d
    }

    fn board() -> Board {
        let mut b = Board::default();
        for n in ["GND", "A", "B"] {
            b.nets.push(Net {
                name: n.into(),
                ..Default::default()
            });
        }
        for (c, nets) in [("R1", [0, 1]), ("R2", [0, 2])] {
            b.components.push(Component {
                designator: c.into(),
                footprint: "0402".into(),
                library_ref: None,
                x: Length(0),
                y: Length(0),
                rotation_deg: 0.0,
                side: Side::Top,
                sheet: None,
                params: Default::default(),
                locked: false,
            });
            for (i, n) in nets.into_iter().enumerate() {
                b.geometry.pads.push(Pad {
                    layer: LayerRef::Copper(0),
                    net: Some(n),
                    component: Some(b.components.len() as u32 - 1),
                    name: (i + 1).to_string(),
                    at: Point::default(),
                    size_x: Length(1),
                    size_y: Length(1),
                    hole: Length(0),
                    shape: PadShape::Rect,
                    rotation_deg: 0.0,
                    outline: Vec::new(),
                    stack: Vec::new(),
                    fab: Default::default(),
                });
            }
        }
        b
    }

    #[test]
    fn netlist_files_list_parts_and_nets() {
        let mut sheet = Sheet {
            drawing: drawing(),
            symbols: vec![Symbol {
                designator: "R1".into(),
                value: Some("10k".into()),
                footprint: "0402".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        sheet.drawing.connect();
        let text = write_netlist(&[&sheet], None, Scope::Automatic, NetlistFormat::Text);
        assert!(text.contains("GND\tR1.1 R2.1\n"), "{text}");
        assert!(text.contains("A\tR1.2\n"), "{text}");
        let net = write_netlist(&[&sheet], None, Scope::Automatic, NetlistFormat::Protel);
        assert!(net.starts_with("[\nR1\n0402\n10k\n"), "{net}");
        assert!(net.contains("[\nR2\n0402\n10k\n"), "{net}");
        assert!(net.contains("(\nGND\nR1-1\nR2-1\n)\n"), "{net}");
    }

    #[test]
    fn directives_make_classes_and_rules() {
        let d = drawing();
        let mut e = d.clone();
        let params = vec![
            ("Impedance".to_string(), "50".to_string()),
            ("Clearance".to_string(), "10mil".to_string()),
        ];
        e.add_directive([1200.0, 0.0], "RF50", &params);
        let mut b = board();
        let p = plan(&[&d], &[&e], &HashMap::new(), &b);
        let text: Vec<String> = p.changes.iter().map(Change::describe).collect();
        assert!(text.contains(&"Add net class RF50".to_string()), "{text:?}");
        assert!(
            text.contains(&"Add B to net class RF50".to_string()),
            "{text:?}"
        );
        for e in &p.edits {
            e.apply(&mut b);
        }
        assert_eq!(b.net_classes[0].members, ["B"]);
        let w = b.rules.iter().find(|r| r.name == "Width_RF50").unwrap();
        assert_eq!(w.params["FAVIMP"], "50");
        assert!(b.rules.iter().any(|r| r.name == "Clearance_RF50"));
        // Done once, it is done: nothing more to carry over.
        let again = plan(&[&e], &[&e], &HashMap::new(), &b);
        assert!(again.changes.is_empty(), "{:?}", again.changes);
        // Undo takes the class and rules away.
        for x in p.edits.iter().rev() {
            x.inverse().apply(&mut b);
        }
        assert!(b.net_classes.is_empty() && b.rules.is_empty());
    }

    #[test]
    fn untouched_sheets_change_nothing() {
        let d = drawing();
        let p = plan(&[&d], &[&d], &HashMap::new(), &board());
        assert!(
            p.changes.is_empty() && p.edits.is_empty(),
            "{:?}",
            p.changes
        );
    }

    #[test]
    fn relabelled_and_joined_pins_move() {
        let d = drawing();
        let mut e = d.clone();
        // R2-2 joins net A by its label.
        e.rename_tag(3, "A");
        let mut b = board();
        let p = plan(&[&d], &[&e], &HashMap::new(), &b);
        assert_eq!(
            p.changes,
            vec![Change::Pin {
                designator: "R2".into(),
                pin: "2".into(),
                from: Some("B".into()),
                to: Some("A".into()),
                new_net: false,
            }]
        );
        p.edits[0].apply(&mut b);
        assert_eq!(b.geometry.pads[3].net, Some(1));
        // Undo puts it back.
        p.edits[0].inverse().apply(&mut b);
        assert_eq!(b.geometry.pads[3].net, Some(2));

        // A new label name makes a new net; a deleted label leaves R1-2
        // alone on no net.
        let mut e = d.clone();
        e.rename_tag(3, "CLK");
        e.delete_tag(2);
        let p = plan(&[&d], &[&e], &HashMap::new(), &board());
        let text: Vec<String> = p.changes.iter().map(Change::describe).collect();
        assert!(
            text.contains(&"Rename net B to CLK".to_string()),
            "{text:?}"
        );
        assert!(
            text.contains(&"R1-2: moves from A to no net".to_string()),
            "{text:?}"
        );
    }

    #[test]
    fn renames_reach_the_board() {
        let d = drawing();
        let mut e = d.clone();
        e.rename_part(1, "R9");
        let renames: HashMap<String, String> = [("R9".to_string(), "R2".to_string())].into();
        let mut b = board();
        let p = plan(&[&d], &[&e], &renames, &b);
        assert_eq!(p.changes.len(), 1, "{:?}", p.changes);
        p.edits[0].apply(&mut b);
        assert_eq!(b.components[1].designator, "R9");
    }

    #[test]
    fn copied_parts_are_added_with_their_nets() {
        let d = drawing();
        let mut e = d.clone();
        // R3: a copy of R2 below it, pin 1 on GND, pin 2 on a new net CLK.
        let n = e.copy_part(1, [0.0, -1000.0], "R3").unwrap();
        assert_eq!(n, 2);
        e.add_label([800.0, -1000.0], "GND");
        e.add_label([1200.0, -1000.0], "CLK");
        let mut b = board();
        let info: HashMap<String, PartInfo> = [(
            "R3".to_string(),
            PartInfo {
                footprint: "0402".into(),
                value: Some("10k".into()),
                ..Default::default()
            },
        )]
        .into();
        let sources = Sources {
            parts: Some(&info),
            library: &[],
            hier: None,
            keep_removed: false,
        };
        let p = plan_with(&[&d], &[&e], &HashMap::new(), &b, sources);
        let text: Vec<String> = p.changes.iter().map(Change::describe).collect();
        assert!(
            text.contains(&"Add R3 (0402) beside the board".to_string()),
            "{text:?}"
        );
        assert_eq!(p.edits.len(), 2, "{text:?}");
        for e in &p.edits {
            e.apply(&mut b);
        }
        assert_eq!(b.components.len(), 3);
        assert_eq!(b.components[2].designator, "R3");
        assert_eq!(b.components[2].param(&["Comment"]), Some("10k"));
        let net = |pad: &str| {
            b.geometry
                .pads
                .iter()
                .find(|p| p.component == Some(2) && p.name == pad)
                .and_then(|p| p.net)
                .map(|n| b.nets[n as usize].name.clone())
        };
        assert_eq!(net("1").as_deref(), Some("GND"));
        assert_eq!(net("2").as_deref(), Some("CLK"));
        // It sits right of the board.
        assert!(b.components[2].x.mil() > 0.0);
        // Planning again finds nothing to do.
        let p = plan_with(&[&e], &[&e], &HashMap::new(), &b, sources);
        assert!(p.changes.is_empty(), "{:?}", p.changes);
        // Without a footprint it is only reported.
        let p = plan(&[&d], &[&e], &HashMap::new(), &board());
        assert!(p
            .changes
            .iter()
            .any(|c| matches!(c, Change::NotOnBoard { .. })));
    }

    /// The test board with one copper layer, its pads spread out, and a
    /// track and via on R2-2's net B.
    fn routed() -> Board {
        let mut b = board();
        b.stackup.layers.push(StackLayer {
            name: "L1".into(),
            altium_id: None,
            kind: LayerKind::Copper,
            thickness: Length::from_mil(1.4),
            dielectric_constant: None,
            loss_tangent: None,
            roughness_um: None,
            material: None,
            spec_ghz: None,
            etch_factor: None,
        });
        for (i, p) in b.geometry.pads.iter_mut().enumerate() {
            p.at = Point::mil(400.0 * i as f64, 0.0);
            p.size_x = Length::from_mil(20.0);
            p.size_y = Length::from_mil(20.0);
        }
        b.geometry.tracks.push(Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(2),
            start: Point::mil(1200.0, 0.0),
            end: Point::mil(1200.0, 300.0),
            width: Length::from_mil(6.0),
            text: false,
        });
        b.geometry.vias.push(Via {
            net: Some(2),
            at: Point::mil(1200.0, 300.0),
            diameter: Length::from_mil(20.0),
            hole: Length::from_mil(10.0),
            from_layer: 0,
            to_layer: 0,
            rings: Vec::new(),
            fab: Default::default(),
        });
        b
    }

    #[test]
    fn tracks_follow_their_pads() {
        let d = drawing();
        let mut e = d.clone();
        // R2-2 joins net A: its track and via go with it.
        e.rename_tag(3, "A");
        let mut b = routed();
        let p = plan(&[&d], &[&e], &HashMap::new(), &b);
        let text: Vec<String> = p.changes.iter().map(Change::describe).collect();
        assert!(
            text.contains(&"Move 1 track and 1 via at R2-2 from B to A".to_string()),
            "{text:?}"
        );
        let mut h = crate::edit::History::default();
        h.apply(&mut b, "eco", p.edits);
        assert_eq!(b.geometry.tracks[0].net, Some(1));
        assert_eq!(b.geometry.vias[0].net, Some(1));
        h.undo(&mut b);
        assert_eq!(b.geometry.tracks[0].net, Some(2));
        assert_eq!(b.geometry.vias[0].net, Some(2));
    }

    #[test]
    fn copper_joining_pads_that_part_is_reported() {
        let d = drawing();
        let mut e = d.clone();
        e.rename_tag(3, "A");
        // A track joins R2-2 to R1-2 (pad 1 at x = 400): both on A after,
        // so it moves; then a track to R1-1 (GND) makes it a split.
        let mut b = routed();
        b.geometry.tracks.push(Track {
            component: None,
            layer: LayerRef::Copper(0),
            net: Some(2),
            start: Point::mil(1200.0, 0.0),
            end: Point::mil(0.0, 0.0),
            width: Length::from_mil(6.0),
            text: false,
        });
        b.geometry.pads[1].net = Some(2);
        b.geometry.pads[0].net = Some(2);
        let p = plan(&[&d], &[&e], &HashMap::new(), &b);
        assert!(
            p.changes.iter().any(|c| matches!(c, Change::Split { .. })),
            "{:?}",
            p.changes
        );
        assert!(!p.changes.iter().any(|c| matches!(c, Change::Copper { .. })));
    }

    #[test]
    fn parts_off_the_sheets_come_off_the_board() {
        let d = drawing();
        let mut e = d.clone();
        e.delete_part(1);
        let mut b = routed();
        let p = plan(&[&d], &[&e], &HashMap::new(), &b);
        let text: Vec<String> = p.changes.iter().map(Change::describe).collect();
        assert!(
            text.contains(&"Remove R2 from the board (removed from the sheets)".to_string()),
            "{text:?}"
        );
        let mut h = crate::edit::History::default();
        h.apply(&mut b, "eco", p.edits);
        assert_eq!(b.components.len(), 1);
        assert_eq!(b.geometry.pads.len(), 2);
        h.undo(&mut b);
        assert_eq!(b.components.len(), 2);
        // Kept when asked.
        let keep = Sources {
            keep_removed: true,
            ..Default::default()
        };
        let p = plan_with(&[&d], &[&e], &HashMap::new(), &b, keep);
        assert!(p.edits.iter().all(|e| !matches!(e, Edit::Parts { .. })));
    }
}
