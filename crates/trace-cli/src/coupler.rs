//! `trace coupler key=value...` and `trace reflectionless key=value...`:
//! each designed, its sizes said, and checked in 3D.

use std::collections::HashMap;
use trace_core::coupler::{self, db, S};
use trace_core::divider::CHIPS;
use trace_core::filter_line::Sub;
use trace_core::reflectless;

pub const HELP: &str = "trace coupler [lo= hi= GHz] [couple=dB down] [z0=] [len= apart= feed= mm]
  [lean= degrees the lines leave each other at] [teeth= mm deep, on their outer edges]
  er= tand= h= t= (mm, h between the planes) rough= (um)
  [gaps=S,S,...: these gaps along it instead] [csv=] [s4p=]
  [board=FILE.tracepcb|PcbDoc] [html=FILE] [hfss=OUT.py]
  [momentum=FILE.bat: a double click solves it in Keysight ADS and compares]
  [seen=FILE.s4p: a solve from before, taken as this one's]
  [solve=UNKNOWNS: checks it in 3D] [rounds=N: and corrects it, N times]
  [measured=FILE.s4p: corrects the gaps given by a solve or measurement]";

pub const HELP_R: &str =
    "trace reflectionless [f0= band= GHz] [top=flat|round] [sections=N] [z0=] [chip=0402|0603|...]
  [ql= qc= quality of the inductors, capacitors]
  [real=DIR,DIR,DIR: folders of makers' .s2p files, one a value: it is made
  of those parts] [esr= ohm of their capacitors at 1 GHz, from a data sheet]
  [solder=yes: the 3D solve has their ends' metal and solder too]
  [esl= nH a capacitor has, cp= pF an inductor has] er= tand= h= t= (mm)
  rough= (um) [feed=mm] [parts=V,V,...: these values instead (ohm, nH, pF)]
  [csv=] [s2p=] [board=FILE.tracepcb|PcbDoc] [html=FILE] [hfss=OUT.py]
  [solve=UNKNOWNS: solves the copper in 3D and fits the parts to it]
  [copper=FILE: keeps that solve, and takes it from there when it is]";

type Keys<'a> = HashMap<&'a str, &'a str>;

fn keys<'a>(rest: &[&'a str]) -> Result<Keys<'a>, String> {
    (rest.iter())
        .map(|r| r.split_once('=').ok_or(format!("{r}: key=value")))
        .collect()
}

fn numbers<'a>(kv: &mut Keys<'a>, to: &mut [(&'a str, &mut f64)]) -> Result<(), String> {
    for (k, to) in to {
        if let Some(v) = kv.remove(k) {
            let n = v.parse::<f64>().ok().filter(|v| *v >= 0.0);
            **to = n.ok_or(format!("{k}={v}: a number"))?;
        }
    }
    Ok(())
}

fn laminate(kv: &mut Keys, s: &mut Sub) -> Result<(), String> {
    let (er, tand, h) = (&mut s.er, &mut s.tand, &mut s.h);
    let (t, rough) = (&mut s.t, &mut s.rough);
    let mut to = [
        ("er", er),
        ("tand", tand),
        ("h", h),
        ("t", t),
        ("rough", rough),
    ];
    numbers(kv, &mut to)
}

fn list(k: &str, v: &str, n: usize) -> Result<Vec<f64>, String> {
    let l: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
    (l.len() == n && l.iter().all(|v| *v > 0.0))
        .then_some(l)
        .ok_or(format!("{k}={v}: {n} number(s) above 0"))
}

fn whole<'a>(kv: &mut Keys<'a>, k: &'a str) -> Result<Option<usize>, String> {
    (kv.remove(k))
        .map(|v| v.parse().map_err(|_| format!("{k}={v}: a whole number")))
        .transpose()
}

fn spent(kv: &Keys, help: &str) -> Result<(), String> {
    match kv.keys().next() {
        Some(k) => Err(format!("{k}: not known\n{help}")),
        None => Ok(()),
    }
}

fn write(p: &str, text: String) -> Result<(), String> {
    std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))?;
    println!("wrote {p}");
    Ok(())
}

fn board(p: &str, b: &trace_core::Board) -> Result<(), String> {
    if p.to_lowercase().ends_with(".pcbdoc") {
        let d = trace_export::to_altium(b, p).map_err(|e| e.to_string())?;
        std::fs::write(p, d).map_err(|e| e.to_string())?;
    } else {
        trace_core::file::save(b, std::path::Path::new(p))?;
    }
    println!("wrote {p}");
    Ok(())
}

fn script(p: &str, of: impl Fn(&str) -> trace_core::hfss::Export) -> Result<(), String> {
    let stem = std::path::Path::new(p).file_stem().unwrap_or_default();
    let e = of(&stem.to_string_lossy());
    write(p, e.script)?;
    for n in e.notes {
        println!("  note: {n}");
    }
    Ok(())
}

fn say(sizes: Vec<(String, String)>, warnings: Vec<String>) {
    for (k, v) in sizes {
        println!("  {k:<26} {v}");
    }
    for w in warnings {
        println!("  ! {w}");
    }
}

pub fn run(rest: &[&str]) -> Result<(), String> {
    if rest == ["help"] {
        println!("{HELP}");
        return Ok(());
    }
    let mut kv = keys(rest)?;
    let mut a = coupler::Ask::default();
    laminate(&mut kv, &mut a.sub)?;
    let mut to = [
        ("lo", &mut a.lo),
        ("hi", &mut a.hi),
        ("couple", &mut a.couple),
        ("z0", &mut a.z0),
        ("len", &mut a.len),
        ("apart", &mut a.apart),
        ("feed", &mut a.feed),
        ("lean", &mut a.lean),
        ("teeth", &mut a.teeth),
    ];
    numbers(&mut kv, &mut to)?;
    let unknowns = whole(&mut kv, "solve")?;
    let rounds = whole(&mut kv, "rounds")?.unwrap_or(0);
    let gaps = kv.remove("gaps");
    let measured = kv.remove("measured");
    let (seen, mom) = (kv.remove("seen"), kv.remove("momentum"));
    let files = ["csv", "s4p", "board", "html", "hfss"].map(|k| kv.remove(k));
    let [csv, s4p, pcb, html, py] = files;
    spent(&kv, HELP)?;
    let mut m = coupler::design(&a)?;
    if let Some(g) = gaps {
        m = m.with_gaps(&list("gaps", g, m.knots.len())?);
    }
    if let Some(p) = measured {
        let n = trace_core::touchstone::read(std::path::Path::new(p))?;
        m = m.corrected(&coupler::from_network(&n)?);
        println!("corrected by {p}");
    }
    let mut solved = Vec::new();
    if let Some(n) = unknowns {
        let check = |m: &coupler::Made| {
            m.solve(n, &mut |l| {
                eprintln!("  {l}");
                true
            })
        };
        let spread = |m: &coupler::Made, s: &[(f64, S)]| {
            let w = m.worst(s);
            (w[0] + a.couple).abs().max((w[1] + a.couple).abs())
        };
        solved = check(&m)?.0;
        println!("3D: within {:.2} dB of {}", spread(&m, &solved), a.couple);
        for i in 0..rounds {
            let next = m.corrected(&solved);
            let seen = check(&next)?.0;
            let (was, is) = (spread(&m, &solved), spread(&next, &seen));
            println!("round {}: within {is:.2} dB, was {was:.2}", i + 1);
            if is >= was {
                break;
            }
            (m, solved) = (next, seen);
        }
    }
    if let Some(p) = seen {
        let n = trace_core::touchstone::read(std::path::Path::new(p))?;
        solved = coupler::from_network(&n)?;
    }
    println!("Coupler, {} to {} GHz, {} dB down", a.lo, a.hi, a.couple);
    say(m.sizes(), m.warnings());
    let g: Vec<String> = m.knots.iter().map(|k| format!("{:.4}", k[2])).collect();
    println!("  gaps={}", g.join(","));
    let own = m.own();
    let mut told = vec![("the lines", &own)];
    if !solved.is_empty() {
        told.push(("in 3D", &solved));
    }
    for (what, s) in told {
        let w = m.worst(s);
        println!(
            "  {what}: coupling {:.2} to {:.2} dB, loss up to {:.2} dB, directivity at least {:.1} dB, reflection {:.1} dB",
            w[0], w[1], w[2], w[3], w[4]
        );
    }
    if let Some(p) = s4p {
        write(
            p,
            m.touchstone(if solved.is_empty() { &own } else { &solved }),
        )?;
    }
    if let Some(p) = mom {
        let s = if solved.is_empty() { &own } else { &solved };
        write(p, m.momentum(&crate::matching::stem(p), s))?;
    }
    if let Some(p) = html {
        write(p, trace_core::view3d::html(&m.model(), "Coupler"))?;
    }
    if let Some(p) = py {
        script(p, |s| m.script(s, unknowns.unwrap_or(400_000)))?;
    }
    if let Some(p) = pcb {
        board(p, &m.to_board())?;
    }
    if let Some(p) = csv {
        let mut o = String::from("GHz,S31,S42,S21");
        if !solved.is_empty() {
            o += ",3D S31,S42,S21,S41,S11,S22";
        }
        o += " (dB)\n";
        for (f, s) in if solved.is_empty() { &own } else { &solved } {
            let d = m.s(*f);
            o += &format!("{f:.5},{:.4},{:.4},{:.4}", db(d.s31), db(d.s42), db(d.s21));
            if !solved.is_empty() {
                for v in [s.s31, s.s42, s.s21, s.s41, s.s11, s.s22] {
                    o += &format!(",{:.4}", db(v));
                }
            }
            o.push('\n');
        }
        write(p, o)?;
    }
    Ok(())
}

/// The solved copper as text: a frequency, then S, a line each.
fn keep(raw: &reflectless::Raw) -> String {
    let mut o = String::new();
    for (f, s) in raw {
        o += &f.to_string();
        for v in s {
            o += &format!(" {:.9} {:.9}", v.re, v.im);
        }
        o.push('\n');
    }
    o
}

fn unkeep(t: &str, n: usize) -> Result<reflectless::Raw, String> {
    (t.lines())
        .map(|l| {
            let v: Vec<f64> = l.split(' ').filter_map(|v| v.parse().ok()).collect();
            if v.len() != 1 + 2 * n * n {
                return Err("copper=: a file of another design".into());
            }
            let s = v[1..].chunks(2).map(|v| reflectless::wave(v[0], v[1]));
            Ok((v[0], s.collect()))
        })
        .collect()
}

pub fn reflectionless(rest: &[&str]) -> Result<(), String> {
    if rest == ["help"] {
        println!("{HELP_R}");
        return Ok(());
    }
    let mut kv = keys(rest)?;
    let mut a = reflectless::Ask::default();
    laminate(&mut kv, &mut a.sub)?;
    let mut to = [
        ("f0", &mut a.f0),
        ("band", &mut a.band),
        ("z0", &mut a.z0),
        ("ql", &mut a.ql),
        ("qc", &mut a.qc),
        ("esl", &mut a.esl),
        ("cp", &mut a.cp),
        ("feed", &mut a.feed),
    ];
    numbers(&mut kv, &mut to)?;
    if let Some(n) = whole(&mut kv, "sections")? {
        a.sections = n;
    }
    if let Some(v) = kv.remove("top") {
        a.flat = match v {
            "flat" => true,
            "round" => false,
            _ => return Err(HELP_R.into()),
        };
    }
    if let Some(v) = kv.remove("chip") {
        a.chip = (CHIPS.iter())
            .position(|c| c.name == v)
            .ok_or(format!("chip={v}: not one of the sizes\n{HELP_R}"))?;
    }
    let unknowns = whole(&mut kv, "solve")?;
    let given = kv.remove("parts");
    let kept = kv.remove("copper");
    let real = kv.remove("real");
    let solder = kv.remove("solder").is_some_and(|v| v != "no");
    let mut esr = 0.0;
    numbers(&mut kv, &mut [("esr", &mut esr)])?;
    let files = ["csv", "s2p", "board", "html", "hfss"].map(|k| kv.remove(k));
    let [csv, s2p, pcb, html, py] = files;
    spent(&kv, HELP_R)?;
    let mut kit = trace_core::realparts::Kit {
        esr,
        ..Default::default()
    };
    for d in real.map_or(Vec::new(), |r| r.split(',').collect()) {
        let n = kit.add(std::path::Path::new(d), CHIPS[a.chip].name)?;
        println!("{d}: {n} parts");
    }
    let kit = (!kit.parts.is_empty()).then(|| std::sync::Arc::new(kit));
    let mut m = reflectless::design_of(&a, kit)?;
    m.soldered = solder;
    if let Some(v) = given {
        let v = list("parts", v, m.parts.len())?;
        (m.parts.iter_mut().zip(v)).for_each(|(p, v)| p.value = v);
    }
    let line = |what: &str, m: &reflectless::Made, s: &[(f64, reflectless::S)]| {
        let w = m.worst(s);
        println!(
            "  {what}: sends back {:.1} dB at most from {} to {} GHz, passes {:.2} dB down, {:.3} to {:.3} GHz",
            w[0],
            a.f0 / 10.0,
            3.0 * a.f0,
            w[1],
            w[2],
            w[3]
        );
        let [ripple, far] = m.flatness(s);
        println!("    flat within {ripple:.2} dB over six tenths of the band; {far:.1} dB at most well beyond it");
    };
    println!("Reflectionless band-pass at {} GHz", a.f0);
    line("the parts alone", &m, &m.alone());
    let mut solved = None;
    if let Some(n) = unknowns {
        // Kept in a file, one solve serves any number of fits.
        let old = kept.and_then(|p| std::fs::read_to_string(p).ok());
        let raw = if let Some(t) = old {
            unkeep(&t, 2 + m.parts.len())?
        } else {
            let sol = trace_core::fem3d::solve(&m.model(), &m.setup(n), |l| {
                eprintln!("  {l}");
                true
            })?;
            let raw = m.raw(&sol);
            if let Some(p) = kept {
                write(p, keep(&raw))?;
            }
            raw
        };
        line("on this copper", &m, &m.filled(&raw));
        if given.is_none() {
            m = m.fitted(&raw);
            line("fitted to it", &m, &m.filled(&raw));
        }
        solved = Some(m.filled(&raw));
    }
    say(m.sizes(), m.warnings());
    let v: Vec<String> = m.parts.iter().map(|p| p.value.to_string()).collect();
    println!("  parts={}", v.join(","));
    let best = solved.unwrap_or_else(|| m.alone());
    if let Some(p) = s2p {
        write(p, m.touchstone(&best))?;
    }
    if let Some(p) = html {
        write(
            p,
            trace_core::view3d::html(&m.shown(), "Reflectionless band-pass"),
        )?;
    }
    if let Some(p) = py {
        script(p, |s| m.script(s, unknowns.unwrap_or(300_000)))?;
    }
    if let Some(p) = pcb {
        board(p, &m.to_board())?;
    }
    if let Some(p) = csv {
        let mut o = String::from("GHz,S11,S21,S22,parts alone S11,S21,S22 (dB)\n");
        for (f, s) in &best {
            let d = m.s(*f);
            o += &format!("{f:.5}");
            for v in s.iter().chain(&d) {
                o += &format!(",{:.4}", db(*v));
            }
            o.push('\n');
        }
        write(p, o)?;
    }
    Ok(())
}

pub const HELP_H: &str =
    "trace hybrid branch-line|ring|wide-90|wide-180 [lo= hi= GHz] [z0=] [iso=dB wanted] [least= feed= mm]
  branch-line: [branches=2..4]; wide ones, strips over each other between
  two planes h apart: [sections=1|3] [mid=MM between the strips] [tuned=V,V,..]
  er= tand= h= t= (mm) rough= (um)
  [across=W,W,.. along=W,.. len=L,L: these sizes instead, mm]
  [csv=] [s4p=] [board=FILE.tracepcb|PcbDoc] [html=FILE] [hfss=OUT.py]
  [solve=UNKNOWNS: checks it in 3D] [rounds=N: and corrects it, N times]
  wide-180: [parts=N: first corrects its coupler, folded pair and long
  line, each solved alone] [whole=no: only that]
  [measured=FILE.s4p: corrects the sizes given by a solve or measurement]";

/// `trace hybrid`: branch-line and ring hybrids, and the wide-band ones.
pub fn hybrid(rest: &[&str]) -> Result<(), String> {
    use trace_core::hybrid;
    let Some((kind, rest)) = rest.split_first().filter(|r| *r.0 != "help") else {
        println!("{HELP_H}");
        return Ok(());
    };
    let kind = (hybrid::Kind::ALL.iter())
        .find(|k| k.0 == *kind)
        .ok_or(HELP_H)?
        .1;
    let mut kv = keys(rest)?;
    let mut a = hybrid::Ask::new(kind);
    laminate(&mut kv, &mut a.sub)?;
    let mut to = [
        ("lo", &mut a.lo),
        ("hi", &mut a.hi),
        ("z0", &mut a.z0),
        ("least", &mut a.least),
        ("feed", &mut a.feed),
        ("mid", &mut a.mid),
        ("iso", &mut a.iso),
    ];
    numbers(&mut kv, &mut to)?;
    let n = if kind.wide() { "sections" } else { "branches" };
    if let Some(n) = whole(&mut kv, n)? {
        a.branches = n;
    }
    let unknowns = whole(&mut kv, "solve")?;
    let rounds = whole(&mut kv, "rounds")?.unwrap_or(0);
    // (The adding one's correction starts with its parts.)
    let half = kind == hybrid::Kind::Wide180;
    let parts = whole(&mut kv, "parts")?;
    let parts = parts.unwrap_or(if rounds > 0 { 2 } else { 0 }) * usize::from(half);
    let whole_too = kv.remove("whole") != Some("no");
    let mine = ["across", "along", "len"].map(|k| kv.remove(k));
    let tuned = kv.remove("tuned");
    let measured = kv.remove("measured");
    let files = ["csv", "s4p", "board", "html", "hfss"].map(|k| kv.remove(k));
    let [csv, s4p, pcb, html, py] = files;
    spent(&kv, HELP_H)?;
    let mut m = hybrid::design(&a)?;
    if let Some(v) = mine[0] {
        m.across = list("across", v, m.across.len())?;
    }
    if let Some(v) = mine[1] {
        m.along = list("along", v, m.along.len())?;
    }
    if let Some(v) = mine[2] {
        m.len.copy_from_slice(&list("len", v, 2)?);
    }
    if let (Some(v), Some(w)) = (tuned, &mut m.wide) {
        let v = list("tuned", v, w.values().len())?;
        w.put(&v.iter().map(|v| v.ln()).collect::<Vec<_>>());
        m.settle()?;
    }
    if let Some(p) = measured {
        let n = trace_core::touchstone::read(std::path::Path::new(p))?;
        m = m.corrected(&hybrid::from_network(&n)?, 0.15);
        println!("corrected by {p}");
        if let Some(w) = &m.wide {
            println!("  strays {:.3?}", w.stray);
            // What those leave, by port and frequency.
            for (f, d) in w.rest.iter().step_by((w.rest.len() / 8).max(1)) {
                let of = |i: usize, k: usize| d[i][k].re.hypot(d[i][k].im);
                println!(
                    "  {f:.2} GHz beyond them: S11 {:.3} S22 {:.3} S33 {:.3} S44 {:.3} S21 {:.3} S31 {:.3} S24 {:.3} S34 {:.3} S41 {:.3} S32 {:.3}",
                    of(0, 0), of(1, 1), of(2, 2), of(3, 3), of(1, 0), of(2, 0), of(1, 3), of(2, 3), of(3, 0), of(2, 1)
                );
            }
        }
    }
    let tell = |m: &hybrid::Made, what: &str, s: &[(f64, hybrid::S)]| {
        let w = m.worst(s);
        println!(
            "  {what}: sends back {:.1} dB, isolation {:.1} dB, halves within {:.2} dB and {:.1} deg, loss {:.2} dB",
            w[0], -w[1], w[2], w[3], w[4]
        );
    };
    let mut solved = Vec::new();
    if let Some(n) = unknowns {
        let check = |m: &hybrid::Made| -> Result<Vec<(f64, hybrid::S)>, String> {
            let sol = trace_core::fem3d::solve(&m.model(), &m.setup(n), |l| {
                eprintln!("  {l}");
                true
            })?;
            Ok(m.solved(&sol))
        };
        if parts > 0 {
            m = m.by_parts(n.min(300_000), parts, &|l| {
                eprintln!("  {l}");
                true
            })?;
            println!("by its parts: {}", m.keys());
            tell(&m, "so far", &m.own());
        }
        if whole_too {
            solved = check(&m)?;
            println!("3D: {:.1} dB", m.poorest(&solved));
        }
        let mut most = 0.2;
        for i in 0..if whole_too { rounds } else { 0 } {
            let next = m.corrected(&solved, most);
            let seen = check(&next)?;
            let (was, is) = (m.poorest(&solved), next.poorest(&seen));
            println!(
                "round {}: from {was:.1} to {is:.1} dB, {}",
                i + 1,
                next.keys()
            );
            if is < was {
                (m, solved) = (next, seen);
            } else {
                most /= 2.0;
            }
        }
    }
    println!("{}, {} to {} GHz", kind.label(), a.lo, a.hi);
    say(m.sizes(), m.warnings());
    println!("  {}", m.keys());
    let own = m.own();
    tell(&m, "the lines", &own);
    if !solved.is_empty() {
        tell(&m, "in 3D", &solved);
    }
    let best = if solved.is_empty() { &own } else { &solved };
    if let Some(p) = s4p {
        write(p, m.touchstone(best))?;
    }
    if let Some(p) = csv {
        let mut t = String::from("GHz,S11,S21,S31,S41,S32,design S11,S21,S31,S41,S32 (dB),phase error from port 1,from port 4 (deg)\n");
        for (f, s) in best {
            t += &format!("{f:.5}");
            for s in [s, &m.s(*f)] {
                for (i, k) in [(0, 0), (1, 0), (2, 0), (3, 0), (2, 1)] {
                    t += &format!(",{:.4}", db(s[i][k]));
                }
            }
            for p in m.phases(s) {
                t += &format!(",{p:.3}");
            }
            t.push('\n');
        }
        write(p, t)?;
    }
    if let Some(p) = html {
        write(p, trace_core::view3d::html(&m.model(), kind.label()))?;
    }
    if let Some(p) = py {
        script(p, |stem| m.script(stem, unknowns.unwrap_or(300_000)))?;
    }
    if let Some(p) = pcb {
        board(p, &m.to_board())?;
    }
    Ok(())
}
