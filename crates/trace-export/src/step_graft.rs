//! A part's STEP file taken over into the board's: its entities renumbered
//! and placed whole, so round faces stay round and its own colours stay.

use super::W;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

/// The file's entities as (number, text), comments left out; `None` where
/// it is not one plain data section.
fn entities(text: &str) -> Option<Vec<(u64, String)>> {
    let mut parts = text.split("DATA;");
    let (_, data) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut it) = (false, data.chars().peekable());
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                quoted = !quoted;
                cur.push(c);
            }
            _ if quoted => match c {
                '\r' | '\n' => {}
                _ if c.is_ascii() => cur.push(c),
                _ => cur.push('?'),
            },
            '/' if it.peek() == Some(&'*') => {
                it.next();
                let mut last = ' ';
                for c in it.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            ';' => {
                let e = std::mem::take(&mut cur);
                if e == "ENDSEC" {
                    return Some(out);
                }
                let (id, body) = e.strip_prefix('#')?.split_once('=')?;
                out.push((id.parse().ok()?, body.to_string()));
            }
            _ if c.is_whitespace() => {}
            _ if c.is_ascii() => cur.push(c),
            _ => return None,
        }
    }
    None
}

/// The text with every reference outside strings passed through `to`.
fn renumber(s: &str, to: impl Fn(u64) -> Option<usize>) -> Option<String> {
    let mut out = String::with_capacity(s.len() + 8);
    let (mut quoted, mut it) = (false, s.chars().peekable());
    while let Some(c) = it.next() {
        out.push(c);
        if c == '\'' {
            quoted = !quoted;
        } else if c == '#' && !quoted {
            let mut n = 0u64;
            while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                n = n.checked_mul(10)?.checked_add(d as u64)?;
                it.next();
            }
            let _ = write!(out, "{}", to(n)?);
        }
    }
    Some(out)
}

/// The references in an entity, outside strings.
fn refs(s: &str) -> Vec<u64> {
    let v = std::cell::RefCell::new(Vec::new());
    renumber(s, |n| {
        v.borrow_mut().push(n);
        Some(0)
    });
    v.into_inner()
}

/// Writes the file's entities and returns its part: product definition,
/// shape and an origin in it. `None`, and nothing written, where the file
/// does not hold exactly one whole part or assembly with exact solids.
pub(super) fn graft(w: &mut W, step: &[u8]) -> Option<(usize, usize, usize)> {
    // Old files are Latin-1, new ones ASCII: only in strings either way.
    let text: String = step.iter().map(|&b| b as char).collect();
    let ents = entities(&text)?;
    let kind = |s: &str| s.split('(').next().unwrap_or("").to_string();
    let by: HashMap<u64, &str> = ents.iter().map(|(i, s)| (*i, s.as_str())).collect();
    if by.len() != ents.len() {
        return None;
    }
    let solid = |s: &str| {
        [
            "MANIFOLD_SOLID_BREP(",
            "BREP_WITH_VOIDS(",
            "SHELL_BASED_SURFACE_MODEL(",
            "FACETED_BREP(",
        ]
        .iter()
        .any(|k| s.starts_with(k))
    };
    if !ents.iter().any(|(_, s)| solid(s)) {
        return None;
    }
    // Products used by another are parts of an assembly.
    let mut used = HashSet::new();
    let mut shown: Vec<(u64, u64)> = Vec::new();
    for (_, s) in &ents {
        match kind(s).as_str() {
            "NEXT_ASSEMBLY_USAGE_OCCURRENCE" => {
                used.insert(*refs(s).get(1)?);
            }
            "SHAPE_DEFINITION_REPRESENTATION" => {
                let r = refs(s);
                let (d, rep) = (*r.first()?, *r.get(1)?);
                if let Some(pd) = by.get(&d).and_then(|s| refs(s).first().copied()) {
                    if by.get(&pd).is_some_and(|s| {
                        kind(s) == "PRODUCT_DEFINITION"
                            || kind(s) == "PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS"
                    }) {
                        shown.push((pd, rep));
                    }
                }
            }
            _ => {}
        }
    }
    shown.retain(|(pd, _)| !used.contains(pd));
    let [(pd, rep)] = shown[..] else {
        return None;
    };
    // The shape gets an origin of ours among its items.
    let body = by.get(&rep)?;
    if !kind(body).ends_with("SHAPE_REPRESENTATION") {
        return None;
    }
    let first = w.n;
    let no: HashMap<u64, usize> = (ents.iter().enumerate())
        .map(|(k, (i, _))| (*i, first + 1 + k))
        .collect();
    let map = |n: u64| no.get(&n).copied();
    let origin = first + ents.len() + 4;
    let mut lines = Vec::with_capacity(ents.len());
    for (i, s) in &ents {
        let mut t = renumber(s, map)?;
        if *i == rep {
            // KIND('name',(items),#context)
            let mut quoted = false;
            let open = t.char_indices().skip(kind(s).len() + 1).find(|&(_, c)| {
                quoted ^= c == '\'';
                c == '(' && !quoted
            });
            let at = open?.0 + 1;
            let sep = if t[at..].starts_with(')') { "" } else { "," };
            t.insert_str(at, &format!("#{origin}{sep}"));
        }
        lines.push(t);
    }
    for l in lines {
        w.add(l);
    }
    let o = w.axis([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    debug_assert_eq!(o, origin);
    Some((map(pd)?, map(rep)?, o))
}
