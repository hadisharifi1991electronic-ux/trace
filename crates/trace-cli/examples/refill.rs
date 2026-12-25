//! Pours all pours of a KiCad or Altium board again and compares with the
//! file's own fill: copper by layer, design rule findings by kind, new open nets.
//! `ALL=1` leaves return paths out of the list of new findings;
//! `NEAR=x,y,r` (mil) prints what lies there, before and after.
//! `cargo run --release -p trace --example refill -- X.kicad_pcb`

use std::collections::BTreeMap;
use trace_core::{drc, pour, Board, LayerRef};

fn copper(b: &Board) -> BTreeMap<u8, f64> {
    let ring = |r: &[trace_core::Point]| {
        let n = r.len();
        let at = |i: usize| (r[i % n].x.mil(), r[i % n].y.mil());
        let twice = |i| at(i).0 * at(i + 1).1 - at(i + 1).0 * at(i).1;
        ((0..n).map(twice).sum::<f64>() / 2.0).abs()
    };
    let mut out = BTreeMap::new();
    for p in b.geometry.polygons.iter().filter(|p| p.pour.is_some()) {
        if let LayerRef::Copper(l) = p.layer {
            let open: f64 = p.holes.iter().map(|h| ring(h)).sum();
            *out.entry(l).or_insert(0.0) += ring(&p.outline) - open;
        }
    }
    out
}

/// What lies within `NEAR`.
fn look(b: &Board, when: &str) {
    let Ok(at) = std::env::var("NEAR") else {
        return;
    };
    let v: Vec<f64> = at.split(',').map(|x| x.parse().unwrap()).collect();
    let near = |x: f64, y: f64| (x - v[0]).abs() < v[2] && (y - v[1]).abs() < v[2];
    let nm = |n: Option<u32>| n.map_or("-".into(), |n| b.nets[n as usize].name.clone());
    println!("--{when}");
    for (i, p) in b.geometry.polygons.iter().enumerate() {
        let on: Vec<String> = p
            .outline
            .iter()
            .chain(p.holes.iter().flatten())
            .filter(|q| near(q.x.mil(), q.y.mil()))
            .map(|q| format!("{:.0},{:.0}", q.x.mil(), q.y.mil()))
            .collect();
        if !on.is_empty() {
            println!(
                "  poly {i} {:?} pour {:?} order {:?} {} n={} : {}",
                p.layer,
                p.pour,
                p.pour.map(|k| b.geometry.pours[k as usize].order),
                nm(p.net),
                p.outline.len(),
                on.join(" ").chars().take(260).collect::<String>()
            );
        }
    }
    if when == "AFTER" {
        return;
    }
    for p in &b.geometry.pads {
        if near(p.at.x.mil(), p.at.y.mil()) {
            println!(
                "  pad {} {:?} {} at {:.1},{:.1} size {:.1}x{:.1} rot {} hole {:.1} outline {}",
                p.name,
                p.layer,
                nm(p.net),
                p.at.x.mil(),
                p.at.y.mil(),
                p.size_x.mil(),
                p.size_y.mil(),
                p.rotation_deg,
                p.hole.mil(),
                p.outline.len()
            );
        }
    }
    for p in &b.geometry.vias {
        if near(p.at.x.mil(), p.at.y.mil()) {
            println!(
                "  via {} at {:.1},{:.1} d {:.1}",
                nm(p.net),
                p.at.x.mil(),
                p.at.y.mil(),
                p.diameter.mil()
            );
        }
    }
    for p in &b.geometry.tracks {
        if near(p.start.x.mil(), p.start.y.mil()) || near(p.end.x.mil(), p.end.y.mil()) {
            println!(
                "  track {:?} {} {:.1},{:.1} - {:.1},{:.1} w {:.1}",
                p.layer,
                nm(p.net),
                p.start.x.mil(),
                p.start.y.mil(),
                p.end.x.mil(),
                p.end.y.mil(),
                p.width.mil()
            );
        }
    }
}

fn main() {
    for path in std::env::args().skip(1) {
        let mut b = match if path.to_ascii_lowercase().ends_with("pcbdoc") {
            trace_altium::read_pcbdoc(&path).map_err(|e| e.to_string())
        } else {
            trace_kicad::read_pcb(&path).map_err(|e| e.to_string())
        } {
            Ok(b) => b,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        println!("{path}: {} zones", b.geometry.pours.len());
        let was = (copper(&b), drc::check(&b, usize::MAX));
        look(&b, "BEFORE");
        let t = std::time::Instant::now();
        b.geometry.polygons.retain(|p| p.pour.is_none());
        pour::pour_missing(&mut b);
        let took = t.elapsed();
        look(&b, "AFTER");
        let now = (copper(&b), drc::check(&b, usize::MAX));
        for (l, a) in &was.0 {
            let n = now.0.get(l).copied().unwrap_or(0.0);
            println!("  layer {l}: {:+.2}% copper", 100.0 * (n - a) / a);
        }
        let mut kinds: BTreeMap<String, [usize; 2]> = BTreeMap::new();
        for (k, v) in [&was.1, &now.1].into_iter().enumerate() {
            for v in v {
                kinds.entry(format!("{:?}", v.kind)).or_default()[k] += 1;
            }
        }
        for (k, [a, n]) in kinds.iter().filter(|(_, v)| v[0] != v[1]) {
            println!("  {k}: {a} -> {n}");
        }
        let key = |v: &drc::Violation| (format!("{:?}", v.kind), v.at.map(|c| c.round() as i64));
        let old: Vec<_> = was.1.iter().map(key).collect();
        for v in now
            .1
            .iter()
            .filter(|v| !old.contains(&key(v)))
            .filter(|v| {
                std::env::var_os("ALL").is_none() || format!("{:?}", v.kind) != "ReturnPath"
            })
            .take(8)
        {
            let nets = v.nets.map(|n| n.map_or("-", |n| &b.nets[n as usize].name));
            println!(
                "    new {:?} {:?} {:?} at {:.1?} layer {:?}, {:.2} for {:.2} ({})",
                v.kind,
                nets,
                v.objects.map(|o| o.map_or("-", |o| o.label())),
                v.at,
                v.layer,
                v.found,
                v.need,
                v.rule
            );
        }
        println!("  poured in {took:.1?}");
    }
}
