//! Compares a KiCad project's sheets with its board, pin by pin:
//! `cargo run --release -p trace-kicad --example schcheck -- X.kicad_sch`
//! (the board is `X.kicad_pcb`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

type Pin = (String, String);

fn main() {
    for path in std::env::args().skip(1) {
        let t = std::time::Instant::now();
        let f = match trace_kicad::read_schematic(&path) {
            Ok(f) => f,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        let ds: Vec<_> = f.sheets.iter().map(|s| &s.sheet.drawing).collect();
        let names: Vec<&str> = f.sheets.iter().map(|s| s.file.as_str()).collect();
        let j = trace_core::hier::join(&ds, Some(&names), f.scope);
        let mut sch: HashMap<Pin, usize> = HashMap::new();
        let (mut loose, mut parts) = (0, BTreeSet::new());
        for (ii, inst) in j.instances.iter().enumerate() {
            let d = ds[inst.sheet];
            for (ni, net) in d.nets.iter().enumerate() {
                for &p in &net.pins {
                    let pin = &d.pins[p as usize];
                    let part = &d.parts[pin.part as usize].designator;
                    parts.insert(part.clone());
                    if net.wires.is_empty() && net.tags.is_empty() && net.pins.len() == 1 {
                        loose += 1;
                    }
                    sch.insert((part.clone(), pin.number.clone()), j.of[ii][ni]);
                }
            }
        }
        println!(
            "{path}: {} sheets, {} parts, {} pins ({loose} on nothing), {} nets, {} missing sheets, {:.2} s",
            ds.len(), parts.len(), sch.len(), j.count, j.missing.len(), t.elapsed().as_secs_f64()
        );
        let Ok(b) = trace_kicad::read_pcb(std::path::Path::new(&path).with_extension("kicad_pcb"))
        else {
            continue;
        };
        // Pins that share a net on one side and not on the other.
        let mut pads: BTreeMap<Pin, u32> = BTreeMap::new();
        for p in &b.geometry.pads {
            if let (Some(c), Some(n)) = (p.component, p.net) {
                pads.insert(
                    (b.components[c as usize].designator.clone(), p.name.clone()),
                    n,
                );
            }
        }
        let mut split: BTreeMap<u32, BTreeMap<usize, Vec<Pin>>> = BTreeMap::new();
        let mut merge: BTreeMap<usize, BTreeMap<u32, Vec<Pin>>> = BTreeMap::new();
        let (mut same, mut none) = (0, Vec::new());
        for (pin, n) in &pads {
            match sch.get(pin) {
                Some(&s) => {
                    same += 1;
                    split
                        .entry(*n)
                        .or_default()
                        .entry(s)
                        .or_default()
                        .push(pin.clone());
                    merge
                        .entry(s)
                        .or_default()
                        .entry(*n)
                        .or_default()
                        .push(pin.clone());
                }
                None => none.push(pin.clone()),
            }
        }
        let bad: Vec<_> = split.iter().filter(|x| x.1.len() > 1).collect();
        let joined: Vec<_> = merge.iter().filter(|x| x.1.len() > 1).collect();
        println!(
            "   board: {} pads with nets, {same} found on the sheets, {} not; {} board nets in pieces, {} joined",
            pads.len(), none.len(), bad.len(), joined.len()
        );
        if !none.is_empty() {
            println!("   not found: {:?}", &none[..none.len().min(6)]);
        }
        for (n, v) in bad.iter().take(6) {
            let v: Vec<_> = v
                .values()
                .map(|p| format!("{}.{} (+{})", p[0].0, p[0].1, p.len() - 1))
                .take(6)
                .collect();
            println!("   split {}: {v:?}", b.nets[**n as usize].name);
        }
        for (_, v) in joined.iter().take(6) {
            let v: Vec<_> = v
                .iter()
                .map(|(n, p)| format!("{} {}.{}", b.nets[*n as usize].name, p[0].0, p[0].1))
                .take(6)
                .collect();
            println!("   joined {v:?}");
        }
    }
}
