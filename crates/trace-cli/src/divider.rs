//! `trace divider splitter|balun key=value...`: designs one, says its
//! sizes and checks it in 3D.

use std::collections::HashMap;
use trace_core::divider::{design, Ask, Kind, Made, Slot, CHIPS, S};
use trace_core::fem3d;

pub const HELP: &str =
    "trace divider splitter|balun|isolated-balun [lo= hi= GHz] [sections=N] [z0=]
  er= tand= h= t= (mm) rough= (um) [least=narrowest line] [feed=mm]
  splitter: chip=0402|0603|0805|1206|2010|2512 [watts= into each input]
  [w1= l1= r1= w2= ... open=W,L strip=W,CLEAR
  slot=W,APART,END W,END L: these sizes instead]
  [csv=FILE] [s3p=FILE] [board=FILE.tracepcb|PcbDoc] [html=FILE] [hfss=OUT.py]
  [solve=UNKNOWNS: checks it in 3D] [rounds=N: and corrects it, N times]
  [resistors=tune: the best ones for what 3D found, without solving again]
  [full=FILE.sNp: what 3D found, each resistor a port after the three]
  [measured=FILE.s3p: corrects the sizes given by a solve (HFSS) or a
  measurement of them, port 1 the common one]";

pub fn run(kind: &str, rest: &[&str]) -> Result<(), String> {
    let kind = (Kind::ALL.iter()).find(|k| k.0 == kind).ok_or(HELP)?.1;
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value"))?;
        kv.insert(k, v);
    }
    let mut take = |k: &str| kv.remove(k);
    let mut a = Ask::new(kind);
    let list = |k: &str, v: &str, n: usize| -> Result<Vec<f64>, String> {
        let l: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
        (l.len() == n && l.iter().all(|v| *v > 0.0))
            .then_some(l)
            .ok_or(format!("{k}={v}: {n} number(s) above 0"))
    };
    let mut n = a.sections as f64;
    for (k, to) in [
        ("lo", &mut a.lo),
        ("hi", &mut a.hi),
        ("z0", &mut a.z0),
        ("er", &mut a.sub.er),
        ("h", &mut a.sub.h),
        ("t", &mut a.sub.t),
        ("least", &mut a.least),
        ("feed", &mut a.feed),
        ("watts", &mut a.watts),
        ("sections", &mut n),
    ] {
        if let Some(v) = take(k) {
            *to = list(k, v, 1)?[0];
        }
    }
    for (k, to) in [("tand", &mut a.sub.tand), ("rough", &mut a.sub.rough)] {
        if let Some(v) = take(k) {
            *to = v.parse().map_err(|_| format!("{k}={v}: a number"))?;
        }
    }
    a.sections = n as usize;
    if let Some(v) = take("chip") {
        a.chip = (CHIPS.iter())
            .position(|c| c.name == v)
            .ok_or(format!("chip={v}: not one of the sizes\n{HELP}"))?;
    }
    let mut m = design(&a)?;
    for (i, s) in m.sections.iter_mut().enumerate() {
        for (c, to) in [("w", &mut s.w), ("l", &mut s.len), ("r", &mut s.r)] {
            let k = format!("{c}{}", i + 1);
            if let Some(v) = take(&k) {
                *to = list(&k, v, 1)?[0];
            }
        }
    }
    for (k, to) in [("open", &mut m.open[..]), ("strip", &mut m.strip[..])] {
        if let Some(v) = take(k) {
            to.copy_from_slice(&list(k, v, to.len())?);
        }
    }
    if let Some(v) = take("slot") {
        let v = list("slot", v, 4)?;
        m.slot = Slot {
            w: v[0],
            apart: v[1],
            end: [v[2], v[3]],
        };
    }
    let order = take("order")
        .map_or(Ok(m.order()), str::parse)
        .map_err(|_| "order=1|2")?;
    let rounds: usize = take("rounds")
        .map_or(Ok(0), str::parse)
        .map_err(|_| "rounds=N")?;
    let measured = take("measured");
    let retune = match take("resistors") {
        None => false,
        Some("tune") => true,
        Some(v) => return Err(format!("resistors={v}: only tune")),
    };
    let full = take("full");
    let files = ["csv", "s3p", "board", "html", "hfss", "solve"].map(&mut take);
    let [csv, s3p, board, html, script, solve] = files;
    if let Some(k) = kv.keys().next() {
        return Err(format!("{k}: not known\n{HELP}"));
    }
    if let Some(p) = measured {
        let n = trace_core::touchstone::read(std::path::Path::new(p))?;
        m = m.corrected(&trace_core::divider::from_network(&n)?, 0.15);
        println!("corrected by {p}");
    }
    let unknowns = match solve {
        Some(v) => v.parse().map_err(|_| "solve=UNKNOWNS")?,
        None => 300_000,
    };
    let check = |m: &mut Made| -> Result<Vec<(f64, S)>, String> {
        // (First-order elements have a fifth of them, and refine from there.)
        let least = match (order, m.order()) {
            (1, 2) => m.enough() / 5,
            (2, 1) => m.enough() * 5,
            _ => m.enough(),
        };
        if unknowns < least {
            eprintln!("  {least} unknowns, for a mesh with every edge of the copper");
        }
        let mut set = m.setup(unknowns.max(least));
        set.order = order;
        let sol = fem3d::solve(&m.model(), &set, |l| {
            eprintln!("  {l}");
            true
        })?;
        if let Some(p) = full {
            std::fs::write(p, every(&sol)).map_err(|e| format!("{p}: {e}"))?;
            println!("wrote {p}");
        }
        if retune {
            let was = m.poorest(&m.solved(&sol));
            *m = m.retuned(&sol);
            let r: Vec<String> = m.sections.iter().map(|s| s.r.to_string()).collect();
            let is = m.poorest(&m.solved(&sol));
            println!(
                "resistors {} ohm: from {was:.1} to {is:.1} dB",
                r.join(", ")
            );
        }
        Ok(m.solved(&sol))
    };
    // Corrected round by round; the best of them stays.
    let mut solved = Vec::new();
    if solve.is_some() {
        solved = check(&mut m)?;
        // From the best so far, in smaller steps after one that failed.
        let mut most = 0.2;
        for i in 0..rounds {
            let mut next = m.corrected(&solved, most);
            let seen = check(&mut next)?;
            let (was, is) = (m.poorest(&solved), next.poorest(&seen));
            println!("round {}: from {was:.1} to {is:.1} dB in 3D", i + 1);
            println!("  {}", next.keys());
            if is < was {
                (m, solved) = (next, seen);
            } else {
                most /= 2.0;
            }
        }
    }
    println!("{}, {} to {} GHz", kind.label(), a.lo, a.hi);
    for (k, v) in m.sizes() {
        println!("  {k:<26} {v}");
    }
    let w = m.worst();
    println!(
        "  in the band: S11 {:.1} dB, S22 {:.1} dB, S32 {:.1} dB, loss up to {:.2} dB over the half",
        w[0], w[1], w[2], w[3]
    );
    for w in m.warnings() {
        println!("  ! {w}");
    }
    let write = |p: &str, text: String| -> Result<(), String> {
        std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
        Ok(())
    };
    if let Some(p) = s3p {
        let own = m.own();
        write(
            p,
            m.touchstone(if solved.is_empty() { &own } else { &solved }),
        )?;
    }
    if let Some(p) = html {
        write(p, trace_core::view3d::html(&m.real(), kind.label()))?;
    }
    if let Some(p) = script {
        let stem = std::path::Path::new(p).file_stem().unwrap_or_default();
        let e = m.script(&stem.to_string_lossy(), unknowns);
        write(p, e.script)?;
        for n in e.notes {
            println!("  note: {n}");
        }
    }
    if let Some(p) = board {
        let b = m.to_board();
        if p.to_lowercase().ends_with(".pcbdoc") {
            let d = trace_export::to_altium(&b, p).map_err(|e| e.to_string())?;
            std::fs::write(p, d).map_err(|e| e.to_string())?;
        } else {
            trace_core::file::save(&b, std::path::Path::new(p))?;
        }
        println!("wrote {p}");
    }
    if !solved.is_empty() {
        println!(
            "  in 3D the poorest in the band: {:.1} dB",
            m.poorest(&solved)
        );
        table(&m, &solved);
    }
    if let Some(p) = csv {
        let mut o = String::from("GHz,S11,S21,S31,S22,S32 (dB)");
        let f: Vec<f64> = if solved.is_empty() {
            m.setup(0).sweep
        } else {
            o += ",3D S11,S21,S31,S22,S32,phase of S31 over -S21 (deg)";
            solved.iter().map(|s| s.0).collect()
        };
        o.push('\n');
        for (i, f) in f.iter().enumerate() {
            o += &format!("{f:.6}");
            for v in dbs(&m.s(*f)) {
                o += &format!(",{v:.4}");
            }
            if let Some((_, s)) = solved.get(i) {
                for v in dbs(s) {
                    o += &format!(",{v:.4}");
                }
                o += &format!(",{:.3}", turn(s));
            }
            o.push('\n');
        }
        write(p, o)?;
    }
    Ok(())
}

fn dbs(s: &S) -> [f64; 5] {
    [s.s11, s.s21, s.s31, s.s22, s.s32].map(|v| 20.0 * v.re.hypot(v.im).max(1e-9).log10())
}

/// How far the second output is from the first's opposite, degrees.
fn turn(s: &S) -> f64 {
    let q = s.s31 / s.s21;
    (-q.im).atan2(-q.re).to_degrees()
}

fn table(m: &Made, solved: &[(f64, S)]) {
    println!("   GHz   design S11    S21    S22    S32 |  3D S11    S21    S31    S22    S32");
    for (f, s) in solved {
        let (a, b) = (dbs(&m.s(*f)), dbs(s));
        println!(
            "  {f:5.2}     {:7.1} {:6.2} {:6.1} {:6.1} | {:7.1} {:6.2} {:6.2} {:6.1} {:6.1}",
            a[0], a[1], a[3], a[4], b[0], b[1], b[2], b[3], b[4]
        );
    }
}

/// A 3D solve with every port it has, as Touchstone.
fn every(sol: &fem3d::Solution) -> String {
    use std::fmt::Write;
    let n = sol.ports.len();
    let z = sol.z_ref.unwrap_or(50.0);
    let mut o = format!(
        "! Trace 3D; ports {}\n# GHz S RI R {z}\n",
        sol.ports.join(", ")
    );
    for (f, s) in sol.f.iter().zip(&sol.s) {
        let _ = write!(o, "{f:.6}");
        for (i, row) in s.chunks(n).enumerate() {
            for (j, v) in row.iter().enumerate() {
                if j > 0 && j % 4 == 0 {
                    o.push_str("\n ");
                }
                let _ = write!(o, " {:.7} {:.7}", v.re, v.im);
            }
            if i + 1 < n {
                o.push_str("\n ");
            }
        }
        o.push('\n');
    }
    o
}
