//! `trace horn key=value...`: a quad-ridged horn.

use std::collections::HashMap;
use trace_core::qrhorn::{design, Ask, Share};

pub const HELP: &str = "trace horn [lo= hi= GHz] [z0=] [side= long= mm: 0 = half a wave]
  [ridge= tip= wall= mm] [foam= mm of absorber on the cavity's back, foamer= foamtand=]
  [coax=1: fed by 0.085 inch coax through a ridge, tip 1.8 mm or more]
  [gap= throat= depth= feed= mm rate= line= : these instead of what the search finds]
  [csv=FILE] [profile=FILE.csv] [s1p=FILE] [html=FILE] [hfss=OUT.py [top=GHz]]
  [solve=UNKNOWNS [top=GHz]: S11 in 3D up to there] [gain=GHz,GHz,... : in 3D]
  Two polarisations, a pin across the gap for each.";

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
    let mut own = [f64::NAN; 6];
    let mut top = f64::INFINITY;
    let [gap, throat, depth, feed, rate, line] = &mut own;
    for (k, to) in [
        ("lo", &mut a.lo),
        ("hi", &mut a.hi),
        ("z0", &mut a.z0),
        ("side", &mut a.side),
        ("long", &mut a.long),
        ("ridge", &mut a.ridge),
        ("tip", &mut a.tip),
        ("wall", &mut a.wall),
        ("foam", &mut a.foam),
        ("foamer", &mut a.foam_er),
        ("foamtand", &mut a.foam_tand),
        ("gap", gap),
        ("throat", throat),
        ("depth", depth),
        ("feed", feed),
        ("rate", rate),
        ("line", line),
        ("top", &mut top),
    ] {
        if let Some(v) = kv.remove(k) {
            let x: f64 = v.parse().map_err(|_| format!("{k}={v}: a number"))?;
            if !(x.is_finite() && x >= 0.0) {
                return Err(format!("{k}={v}: 0 or more"));
            }
            *to = x;
        }
    }
    if let Some(v) = kv.remove("coax") {
        a.coax = v != "0";
        a.tip = a.tip.max(if a.coax { 1.8 } else { 0.0 });
    }
    let files = ["csv", "profile", "s1p", "html", "hfss", "solve", "gain"].map(|k| kv.remove(k));
    let [csv, profile, s1p, html, script, solve, gain] = files;
    if let Some(k) = kv.keys().next() {
        return Err(format!("{k}: not known\n{HELP}"));
    }
    let mut m = design(&a)?;
    let d = &mut m.dials;
    let to = [
        &mut d.gap,
        &mut d.throat,
        &mut d.depth,
        &mut d.feed,
        &mut d.rate,
        &mut d.line,
    ];
    let some = own.iter().any(|v| v.is_finite());
    let names = ["gap", "throat", "depth", "feed", "rate", "line"];
    let mut left = String::new();
    for ((v, to), name) in own.into_iter().zip(to).zip(names) {
        if v.is_finite() {
            *to = v;
        } else if some {
            left += &format!(" {name}={:.3}", *to);
        }
    }
    if !left.is_empty() {
        println!(
            "  ! chosen for this band, another for another:{left}; give them to keep one horn"
        );
    }
    println!("Quad-ridged horn, {} to {} GHz", a.lo, a.hi);
    for (k, v) in m.sizes() {
        println!("  {k:<18} {v}");
    }
    let quick = m.line().ok_or("this shape cannot be worked out")?;
    let v = m.sweep(201);
    println!("    GHz   VSWR  S11 dB");
    for a in v.iter().step_by(10) {
        println!("  {:6.3}  {:5.2}  {:6.1}", a.f, a.vswr(), a.s11_db());
    }
    let worst = v.iter().map(|a| a.vswr()).fold(1.0, f64::max);
    println!("  in the band: VSWR up to {worst:.2} (quick calculation)");
    for w in m.warnings() {
        println!("  ! {w}");
    }
    let write = |p: &str, text: String| -> Result<(), String> {
        std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
        Ok(())
    };
    if let Some(p) = html {
        let model = m.model(Share::Whole, a.lo);
        write(p, trace_core::view3d::html(&model, "Quad-ridged horn"))?;
    }
    if let Some(p) = script {
        let stem = std::path::Path::new(p).file_stem().unwrap_or_default();
        let e = m.script(&stem.to_string_lossy(), top);
        write(p, e.script)?;
        for n in e.notes {
            println!("  note: {n}");
        }
    }
    if let Some(p) = profile {
        write(p, m.profile())?;
    }
    let say = |l: &str| {
        eprintln!("  {l}");
        true
    };
    let mut s = v.iter().map(|a| (a.f, a.s11)).collect::<Vec<_>>();
    let n = solve.map_or(Ok(250_000), |n| n.parse());
    let n = n.map_err(|_| "solve=UNKNOWNS")?;
    if solve.is_some() {
        let r = m.solve(n, &m.bands(top), say)?;
        println!("  in 3D:  GHz  S11 dB (quick)");
        for (f, s) in &r.s11 {
            let db = 20.0 * s.norm().max(1e-9).log10();
            println!("  {f:10.3}  {db:6.1}  ({:.1})", quick.at(*f).s11_db());
        }
        println!("  last pass moved S by {:.3}", r.moved);
        s = r.s11;
    }
    if let Some(at) = gain {
        let at: Result<Vec<f64>, _> = at.split(',').map(str::parse).collect();
        let at = at.map_err(|_| "gain=GHz,GHz,...")?;
        for g in m.gains(n, &at, say)? {
            let w = g
                .beam
                .map(|b| b.map_or("-".to_string(), |b| format!("{b:.0}°")));
            println!(
                "  {:.3} GHz: gain {:.1} dBi, beam {} by {}",
                g.f, g.gain, w[0], w[1]
            );
        }
    }
    if let Some(p) = s1p {
        write(p, m.touchstone(&s))?;
    }
    if let Some(p) = csv {
        let mut o = String::from("GHz,VSWR,S11 dB\n");
        for a in &v {
            o += &format!("{:.6},{:.4},{:.3}\n", a.f, a.vswr(), a.s11_db());
        }
        write(p, o)?;
    }
    Ok(())
}
