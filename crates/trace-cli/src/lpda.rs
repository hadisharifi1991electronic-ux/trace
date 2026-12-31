//! `trace lpda key=value...`: a log-periodic antenna on a board.

use std::collections::HashMap;
use trace_core::lpda::{design, Ask, Made};

pub const HELP: &str = "trace lpda [lo= hi= GHz] [tau=0.7..0.97] [sigma=0.03..0.25] [z0=]
  er= tand= h= t= (mm) rough= (um) [slim=dipole length over strip width]
  [least=narrowest strip, mm] [boom= tail= nose= mm: these instead]
  [csv=FILE] [s1p=FILE] [board=FILE.tracepcb|PcbDoc] [html=FILE] [hfss=OUT.py]
  [solve=UNKNOWNS [at=GHz]: checks it in 3D, with the gain there]
  tau and sigma up: more gain, a longer antenna.";

pub fn run(rest: &[&str]) -> Result<(), String> {
    if rest == ["help"] {
        println!("{HELP}");
        return Ok(());
    }
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value\n{HELP}"))?;
        kv.insert(k, v);
    }
    let mut a = Ask::default();
    let mut own = [f64::NAN; 3];
    let mut at = f64::NAN;
    let [boom, tail, nose] = &mut own;
    for (k, to) in [
        ("lo", &mut a.lo),
        ("hi", &mut a.hi),
        ("tau", &mut a.tau),
        ("sigma", &mut a.sigma),
        ("z0", &mut a.z0),
        ("er", &mut a.sub.er),
        ("tand", &mut a.sub.tand),
        ("h", &mut a.sub.h),
        ("t", &mut a.sub.t),
        ("rough", &mut a.sub.rough),
        ("slim", &mut a.slim),
        ("least", &mut a.least),
        ("boom", boom),
        ("tail", tail),
        ("nose", nose),
        ("at", &mut at),
    ] {
        if let Some(v) = kv.remove(k) {
            let x: f64 = v.parse().map_err(|_| format!("{k}={v}: a number"))?;
            if !(x.is_finite() && x >= 0.0) {
                return Err(format!("{k}={v}: 0 or more"));
            }
            *to = x;
        }
    }
    let files = ["csv", "s1p", "board", "html", "hfss", "solve"].map(|k| kv.remove(k));
    let [csv, s1p, board, html, script, solve] = files;
    if let Some(k) = kv.keys().next() {
        return Err(format!("{k}: not known\n{HELP}"));
    }
    let mut m = design(&a)?;
    for (v, to) in own.into_iter().zip([&mut m.boom, &mut m.tail, &mut m.nose]) {
        if v.is_finite() {
            *to = v;
        }
    }
    println!("Log-periodic antenna, {} to {} GHz", a.lo, a.hi);
    for (k, v) in m.sizes() {
        println!("  {k:<18} {v}");
    }
    let f = m.sweep(m.points());
    let v = m.over(&f);
    if v.len() < f.len() {
        return Err("this feed line cannot be worked out".into());
    }
    println!("    GHz   VSWR  S11 dB  gain dBi  front/back  beam (board's plane, across)");
    for a in v.iter().step_by((v.len() / 20).max(1)) {
        println!(
            "  {:6.3}  {:5.2}  {:6.1}  {:7.2}  {:9.1}   {:4.0}  {:4.0}",
            a.f,
            a.vswr(),
            a.s11_db(),
            a.gain,
            a.front_back,
            a.beam[0],
            a.beam[1]
        );
    }
    let w = Made::worst(&v);
    println!(
        "  in the band: VSWR up to {:.2}, gain {:.1} to {:.1} dBi",
        w[0], w[1], w[2]
    );
    for w in m.warnings() {
        println!("  ! {w}");
    }
    let write = |p: &str, text: String| -> Result<(), String> {
        std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
        Ok(())
    };
    if let Some(p) = html {
        let t = "Log-periodic antenna";
        write(p, trace_core::view3d::html(&m.model(), t))?;
    }
    if let Some(p) = script {
        let stem = std::path::Path::new(p).file_stem().unwrap_or_default();
        let e = m.script(&stem.to_string_lossy());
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
    let mut s = v.iter().map(|a| (a.f, a.s11)).collect::<Vec<_>>();
    if let Some(n) = solve {
        let n = n.parse().map_err(|_| "solve=UNKNOWNS")?;
        let at = if at.is_finite() {
            at
        } else {
            (a.lo * a.hi).sqrt()
        };
        let r = m.solve(n, at, |l| {
            eprintln!("  {l}");
            true
        })?;
        println!("  in 3D:  GHz  S11 dB (the wires')");
        for (f, s) in &r.s11 {
            let own = m.at(*f).map_or(0.0, |a| a.s11_db());
            println!(
                "  {f:10.3}  {:6.1}  ({own:.1})",
                20.0 * s.norm().max(1e-9).log10()
            );
        }
        if let Some(w) = m.at(at) {
            println!(
                "  at {at:.3} GHz: gain {:.2} dBi in 3D ({:.2}), front/back {:.1} dB ({:.1}), dS {:.3}",
                r.gain, w.gain, r.front_back, w.front_back, r.moved
            );
        }
        s = r.s11;
    }
    if let Some(p) = s1p {
        write(p, m.touchstone(&s))?;
    }
    if let Some(p) = csv {
        let mut o = String::from("GHz,VSWR,S11 dB,gain dBi,front/back dB,beam in plane,across\n");
        for a in &v {
            o += &format!(
                "{:.6},{:.4},{:.3},{:.3},{:.2},{:.1},{:.1}\n",
                a.f,
                a.vswr(),
                a.s11_db(),
                a.gain,
                a.front_back,
                a.beam[0],
                a.beam[1]
            );
        }
        write(p, o)?;
    }
    Ok(())
}
