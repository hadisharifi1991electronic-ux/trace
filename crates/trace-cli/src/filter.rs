//! `trace filter KIND key=value...`: designs a filter, says its dimensions,
//! and checks and corrects it in 3D.

use std::collections::HashMap;
use trace_core::fem3d;
use trace_core::filter::Shape;
use trace_core::filter_any::{design, lift, run_from_file, run_of, unsettled, Ask, Family, Made};

pub const HELP: &str = "trace filter KIND [lo= hi= GHz] [order=N] [ripple=dB | butterworth=1] [z0=]
  printed: er= tand= h= t= (mm) [strip=1: h between its two grounds] zr= zhi= zlo= via=
  siw: er= tand= h= t= via= [wide= between the rows of vias] [pitch=]
  waveguide: guide=W,H,IRIS (mm); helical: side=MM
  film-*: strips of gold on alumina, as printed; ceramic: side= of the blocks (mm)
  suspended: order= of the high-pass, low= of the low-pass (0: none), er= tand=
    h= the board, housing=WIDTH,HEIGHT inside (width 0: chosen) thin= narrow strips
  ltcc: er= tand= h= (between plates) notch=UNDER,OVER (GHz, 0: none) room=X,Y (mm)
  crystal: fs= (Hz) lm= (H) rm= c0= (F) width= (Hz); LC: coil=1 starts with the inductor
  any of copper: rough=RMS roughness in um
  [csv=FILE] [s2p=FILE] [cir=FILE] [board=FILE.tracepcb|PcbDoc] [hfss=OUT.py]
  [solve=UNKNOWNS] [rounds=N: solve, correct the dimensions, solve again...]
  [measured=FILE.s2p: corrects the dimensions from a solve (HFSS) or a
   measurement of this same filter first]
  [built=A,B,...: the copper that was measured, where it was itself a corrected
   one: every gap (overlap), length and tap as listed, mm]";

pub fn run(kind: &str, rest: &[&str]) -> Result<(), String> {
    let all = Family::all();
    let family = (all.iter()).find(|f| f.0 == kind).map(|f| f.1).ok_or({
        let words: Vec<&str> = all.iter().map(|f| f.0).collect();
        format!("{HELP}\nkinds: {}", words.join(", "))
    })?;
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value"))?;
        kv.insert(k, v);
    }
    let mut take = |k: &str| kv.remove(k);
    let mut a = Ask::new(family);
    {
        let mut num = |k: &str, to: &mut f64| -> Result<(), String> {
            if let Some(v) = take(k) {
                *to = v.parse().map_err(|_| format!("{k}={v}: a number"))?;
            }
            Ok(())
        };
        num("lo", &mut a.band.lo)?;
        num("hi", &mut a.band.hi)?;
        num("z0", &mut a.z0)?;
        num("zr", &mut a.zr)?;
        num("zhi", &mut a.z_hi)?;
        num("zlo", &mut a.z_lo)?;
        num("via", &mut a.via)?;
        num("er", &mut a.sub.er)?;
        num("tand", &mut a.sub.tand)?;
        num("h", &mut a.sub.h)?;
        num("t", &mut a.sub.t)?;
        num("side", &mut a.side)?;
        num("rough", &mut a.rough)?;
        num("wide", &mut a.siw[0])?;
        num("pitch", &mut a.siw[1])?;
        num("fs", &mut a.crystal.fs)?;
        num("lm", &mut a.crystal.lm)?;
        num("rm", &mut a.crystal.rm)?;
        num("c0", &mut a.crystal.c0)?;
        num("width", &mut a.width_hz)?;
        num("thin", &mut a.thin)?;
        let mut low = a.low as f64;
        num("low", &mut low)?;
        a.low = low as usize;
        let mut order = a.band.order as f64;
        num("order", &mut order)?;
        a.band.order = order as usize;
        let mut ripple = 0.1;
        num("ripple", &mut ripple)?;
        a.band.shape = Shape::Chebyshev(ripple);
    }
    if take("butterworth") == Some("1") {
        a.band.shape = Shape::Butterworth;
    }
    a.sub.strip = take("strip") == Some("1");
    a.coil = take("coil") == Some("1");
    if let Some(g) = take("guide") {
        let v: Vec<f64> = g.split(',').filter_map(|x| x.parse().ok()).collect();
        a.guide = Some(v.try_into().map_err(|_| "guide=W,H,IRIS in mm")?);
    }
    for (k, to) in [
        ("housing", &mut a.housing),
        ("notch", &mut a.notch),
        ("room", &mut a.room),
    ] {
        if let Some(g) = take(k) {
            let v: Vec<f64> = g.split(',').filter_map(|x| x.parse().ok()).collect();
            *to = v.try_into().map_err(|_| format!("{k}={g}: two numbers"))?;
        }
    }
    let csv = take("csv");
    let s2p = take("s2p");
    let cir = take("cir");
    let board = take("board");
    let script = take("hfss");
    let solve = take("solve");
    let measured = take("measured");
    let built = take("built");
    let rounds: usize = take("rounds").and_then(|v| v.parse().ok()).unwrap_or(1);
    if let Some(k) = kv.keys().next() {
        return Err(format!("{k}: not known\n{HELP}"));
    }
    let mut m = design(&a)?;
    println!("{}", family.label());
    show(&m);
    if let Some(p) = measured {
        let text = std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?;
        let of = match built {
            None => m.clone(),
            Some(v) => {
                let v: Result<Vec<f64>, _> = v.split(',').map(str::parse).collect();
                (v.ok().and_then(|v| m.built(&v)))
                    .ok_or("built=: every gap, length and tap as listed (printed, suspended)")?
            }
        };
        let run = run_from_file(&of, &text).map_err(|e| format!("{p}: {e}"))?;
        m = m
            .corrected(&[run])
            .ok_or("measured=: only printed, suspended and siw filters are corrected")?;
        println!("corrected from {p}:");
        show(&m);
        let left = match &m {
            Made::Printed(p) => p.miss,
            Made::Suspended(p) => p.miss,
            _ => 0.0,
        };
        if left > 0.0 {
            println!("  so corrected, the calculation is within {left:.3} of the file (S as a size, rms)");
        }
    }
    let unknowns = match solve {
        Some(v) => v.parse::<usize>().map_err(|_| "solve=UNKNOWNS")?,
        None => 250_000,
    };
    let mut last = None;
    if solve.is_some() {
        let mut runs = Vec::new();
        let mut shapes = Vec::new();
        for i in 0..rounds {
            if i > 0 {
                let Some(next) = m.corrected(&runs) else {
                    break;
                };
                m = next;
                println!("corrected, round {}:", i + 1);
                show(&m);
            }
            let setup = m.setup(unknowns);
            let sol = fem3d::solve(&m.solved()?, &setup, |l| {
                println!("  {l}");
                true
            })?;
            let (of, f, s) = run_of(&m, &sol);
            let up = lift(&of);
            if up > 1.0005 {
                println!(
                    "  3D frequencies are {:.1} % up: the solver has the copper without its thickness",
                    100.0 * (up - 1.0)
                );
            }
            let net = m.response(&f);
            println!("  GHz       design S11   S21     3D S11   S21  (dB)");
            for (k, f) in f.iter().enumerate() {
                let d = s[k].map(|v| 20.0 * v.max(1e-9).log10());
                println!(
                    "  {f:<9.4} {:9.2} {:7.2} {:9.2} {:7.2}",
                    net[k][0], net[k][1], d[0], d[1]
                );
            }
            if let Some(w) = unsettled(&sol) {
                println!("  ! {w}");
            }
            shapes.push(m.clone());
            runs.push((of, f.clone(), s.clone()));
            last = Some((f, s));
        }
        // Keep the round with the least reflection in the band: on a mesh
        // that moves, a correction can also make things worse.
        let worst = |r: &trace_core::filter_any::Run| {
            (r.1.iter().zip(&r.2))
                .filter(|(f, _)| **f >= a.band.lo && **f <= a.band.hi)
                .fold(0.0, |m: f64, (_, s)| m.max(s[0]))
        };
        let best = (0..runs.len()).min_by(|x, y| worst(&runs[*x]).total_cmp(&worst(&runs[*y])));
        if let Some(i) = best.filter(|i| i + 1 < runs.len()) {
            println!("round {} was the best: kept", i + 1);
            let (_, f, s) = runs.swap_remove(i);
            m = shapes.swap_remove(i);
            last = Some((f, s));
        }
    }
    let write = |p: &str, text: String| -> Result<(), String> {
        std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
        Ok(())
    };
    if let Some(p) = csv {
        let mut o = String::from("GHz,S11 dB,S21 dB,S11 3D dB,S21 3D dB\n");
        let f = last.as_ref().map_or(m.sweep(401), |l| l.0.clone());
        for (k, (f, r)) in f.iter().zip(m.response(&f)).enumerate() {
            o += &format!("{f:.9},{:.4},{:.4}", r[0], r[1]);
            if let Some((_, s)) = &last {
                let d = s[k].map(|v| 20.0 * v.max(1e-9).log10());
                o += &format!(",{:.4},{:.4}", d[0], d[1]);
            }
            o.push('\n');
        }
        write(p, o)?;
    }
    if let Some(p) = s2p {
        write(p, m.touchstone()?)?;
    }
    if let Some(p) = cir {
        let l = m
            .ladder()
            .ok_or("cir=: only a filter of parts has a SPICE deck")?;
        let f = m.sweep(2);
        write(p, l.deck(&family.label(), f[0] * 1e9, f[1] * 1e9))?;
    }
    if let Some(p) = script {
        let title = format!("Trace: {} filter", family.label());
        let e = m.hfss(unknowns, &title)?;
        write(p, e.script)?;
        for n in e.notes {
            println!("  note: {n}");
        }
    }
    if let Some(p) = board {
        let b = m.to_board()?;
        let path = std::path::Path::new(p);
        if p.to_lowercase().ends_with(".pcbdoc") {
            let d = trace_export::to_altium(&b, p).map_err(|e| e.to_string())?;
            std::fs::write(path, d).map_err(|e| e.to_string())?;
        } else {
            trace_core::file::save(&b, path)?;
        }
        println!("wrote {p}");
    }
    Ok(())
}

fn show(m: &Made) {
    for (k, v) in m.sizes() {
        println!("  {k:<28} {v}");
    }
    let [lo, hi] = m.edges();
    let mid = if lo <= 0.0 {
        hi / 2.0
    } else {
        (lo * hi).sqrt()
    };
    let r = m.response(&[mid])[0];
    println!("  at {mid:.6} GHz: loss {:.2} dB", -r[1]);
    for w in m.warnings(0.1) {
        println!("  ! {w}");
    }
}
