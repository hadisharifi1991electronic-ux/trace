//! `trace mux key=value...`: a microstrip diplexer or triplexer.

use std::collections::HashMap;
use trace_core::fem3d;
use trace_core::mux::{from_network, Ask, Channel, Limits, Made, Run, S};

pub const HELP: &str = "trace mux [bands=0/1.9,2.4/4 GHz: two or three, the lowest first]
  [order=5,5: stubs of each] [apart=dB: into the others' bands] [over=dB:
  just over the last band] [z0=] er= tand= h= t= (mm) rough= (um)
  [thin= wide= gap=: narrowest and widest strip, finest gap, mm] [via=mm]
  [dims=A,B,...: these dimensions, as `dims=` prints them]
  [solve=UNKNOWNS: checks it in 3D, each band's filter alone and joined
  [rounds=N: and corrects it, N times] [keep=NAME: writes each one's
  NAME_ROUND_BAND.s2p, .slopes and NAME_ROUND.dims] [kept=NAME_ROUND,...: corrects
  dims= by those, unsolved, the last of them its own] [near=%: and keeps each
  dimension about so close to the last solved]
  [whole=1: all in one model instead]]
  [best=STARTS: searches from so many starts for the best worst case against
  [refl=15] [loss=1,1.6: each band's] [isolation=40] dB [slack=0.4: bands
  wider, %] [etch=mm and spread=%: at every corner of the strips' width and
  the permittivity]]
  [arm=N: that band's filter alone on the junction]
  [measured=FILE.sNp: corrects the dimensions given by a solve (HFSS) or a
  measurement of them, port 1 the common one; with kept= by both]
  [csv=FILE] [snp=FILE] [board=FILE.tracepcb|PcbDoc] [html=FILE] [hfss=OUT.py]";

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
    let num = |k: &str, v: &str| -> Result<f64, String> {
        (v.parse().ok())
            .filter(|x: &f64| x.is_finite() && *x >= 0.0)
            .ok_or(format!("{k}={v}: a number, 0 or more"))
    };
    if let Some(v) = kv.remove("bands") {
        let mut l = Vec::new();
        for b in v.split(',') {
            let (lo, hi) = b.split_once('/').ok_or("bands=LO/HI,LO/HI")?;
            l.push(Channel {
                lo: num("bands", lo)?,
                hi: num("bands", hi)?,
                order: 5,
            });
        }
        a.bands = l;
    }
    if let Some(v) = kv.remove("order") {
        let l: Vec<usize> = v.split(',').filter_map(|x| x.parse().ok()).collect();
        if l.len() != a.bands.len() {
            return Err("order=: one for each band".into());
        }
        (a.bands.iter_mut().zip(l)).for_each(|(b, n)| b.order = n);
    }
    for (k, to) in [
        ("apart", &mut a.apart),
        ("over", &mut a.over),
        ("z0", &mut a.z0),
        ("er", &mut a.sub.er),
        ("tand", &mut a.sub.tand),
        ("h", &mut a.sub.h),
        ("t", &mut a.sub.t),
        ("rough", &mut a.sub.rough),
        ("thin", &mut a.thin),
        ("wide", &mut a.wide),
        ("gap", &mut a.gap),
        ("via", &mut a.via),
    ] {
        if let Some(v) = kv.remove(k) {
            *to = num(k, v)?;
        }
    }
    let rounds: usize = (kv.remove("rounds"))
        .map_or(Ok(0), str::parse)
        .map_err(|_| "rounds=N")?;
    let best: Option<usize> = (kv.remove("best"))
        .map(|v| v.parse().map_err(|_| "best=STARTS"))
        .transpose()?;
    let mut lim = Limits::default();
    if let Some(v) = kv.remove("loss") {
        lim.loss = v
            .split(',')
            .map(|v| num("loss", v))
            .collect::<Result<_, _>>()?;
    }
    for (k, to, by) in [
        ("refl", &mut lim.refl, 1.0),
        ("isolation", &mut lim.apart, 1.0),
        ("slack", &mut lim.slack, 0.01),
        ("etch", &mut lim.etch, 1.0),
        ("spread", &mut lim.er, 0.01),
    ] {
        if let Some(v) = kv.remove(k) {
            *to = by * num(k, v)?;
        }
    }
    let whole = kv.contains_key("whole");
    kv.remove("whole");
    let keep = kv.remove("keep");
    let known = kv.remove("kept");
    let near = kv.remove("near").map(|v| num("near", v)).transpose()?;
    let keys = [
        "dims", "measured", "solve", "csv", "snp", "board", "html", "hfss", "arm",
    ];
    let [dims, measured, solve, csv, snp, board, html, script, alone] = keys.map(|k| kv.remove(k));
    if let Some(k) = kv.keys().next() {
        return Err(format!("{k}: not known\n{HELP}"));
    }
    let mut m = match dims {
        Some(v) => {
            let l: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
            Made::built(&a, &l)?
        }
        None => Made::design(&a)?,
    };
    let (measured, both) = match known {
        Some(_) => (None, measured),
        None => (measured, None),
    };
    if let Some(p) = measured {
        let n = trace_core::touchstone::read(std::path::Path::new(p))?;
        let s = from_network(&n, a.bands.len() + 1)?;
        m = m.corrected(&[(m.clone(), n.f, s)]);
        println!(
            "corrected by {p}: so changed, the calculation is within {:.3} of it (S as a size, rms)",
            m.miss
        );
    }
    if let Some(k) = alone {
        let k: usize = k.parse().map_err(|_| "arm=1 to the number of bands")?;
        if !(1..=m.arms.len()).contains(&k) {
            return Err("arm=1 to the number of bands".into());
        }
        m = m.alone(k - 1);
    }
    if let Some(name) = known {
        // Solves kept before, round by round: of the dimensions beside them,
        // the last of these very ones.
        let mut rounds = Vec::new();
        for name in name.split(',') {
            let was = match std::fs::read_to_string(format!("{name}.dims")) {
                Ok(l) => {
                    let l: Vec<f64> = l.trim().split(',').filter_map(|x| x.parse().ok()).collect();
                    Made::built(&a, &l)?
                }
                Err(_) => m.clone(),
            };
            let mut runs = Vec::new();
            for k in 0..m.arms.len() {
                let p = format!("{name}_{}.s2p", k + 1);
                let mut of =
                    (was.alone(k).as_solver()).ok_or("The field solver gave no answer.")?;
                if !std::path::Path::new(&p).exists() {
                    println!("  {p}: not there, that band left out");
                    runs.push((of, vec![], vec![]));
                    continue;
                }
                let n = trace_core::touchstone::read(std::path::Path::new(&p))?;
                let s = from_network(&n, 2)?;
                if let Ok(t) = std::fs::read_to_string(format!("{name}_{}.slopes", k + 1)) {
                    of.read_slopes(&t)?;
                }
                runs.push((of, n.f, s));
            }
            rounds.push(runs);
        }
        if let Some(r) = rounds.last().filter(|r| r.iter().all(|r| !r.1.is_empty())) {
            seen(&m, r)?;
        }
        for (k, arm) in m.foreseen(&rounds).iter().enumerate() {
            println!(
                "  band {}: what the rounds before foresaw, off by (S11, S21):",
                k + 1
            );
            for (f, [a, b, c, d]) in arm {
                println!(
                    "  {f:6.3}  {a:.3}  {b:.3}; what was left over carried along: {c:.3}  {d:.3}"
                );
            }
        }
        if let (Some(by), Some(r)) = (near, rounds.last()) {
            let of = r.iter().flat_map(|r| r.0.dials()).collect();
            m.near = Some((of, 0.01 * by));
        }
        m = match both {
            Some(p) => {
                let n = trace_core::touchstone::read(std::path::Path::new(p))?;
                let s = from_network(&n, a.bands.len() + 1)?;
                m.corrected_by_both(&rounds, &n.f, &s)
            }
            None => m.corrected_by_arms(&rounds),
        };
        let v: Vec<String> = (m.known.iter())
            .map(|v| format!("{:+.1}", 100.0 * v))
            .collect();
        println!(
            "each dimension counts for so much more (%): {}",
            v.join(" ")
        );
        println!("corrected by {name}, within {:.3} of it", m.miss);
        for (k, r) in m.rest.iter().enumerate() {
            println!(
                "  band {}: what is left, carried along: GHz, S11, S21",
                k + 1
            );
            for (f, s) in r.iter() {
                println!(
                    "  {f:6.3}  {:+.3} {:+.3}j  {:+.3} {:+.3}j",
                    s[0].re, s[0].im, s[2].re, s[2].im
                );
            }
        }
    }
    if let Some(n) = best {
        m = m.search(&lim, n, &mut |l| {
            eprintln!("  {l}");
            true
        })?;
        println!(
            "the best worst case of {} starts, each demand's share of its limit:",
            n + 1
        );
        for ([w, er], u) in m.share(&lim).1 {
            println!(
                "  strips {:+.0} um, permittivity {:+.1} %: {:.0} %",
                1e3 * w,
                100.0 * er,
                100.0 * u
            );
        }
    }
    let mut last: Option<(Vec<f64>, Vec<S>)> = None;
    if let Some(v) = solve {
        let unknowns: usize = v.parse().map_err(|_| "solve=UNKNOWNS")?;
        let mut say = |l: &str| {
            eprintln!("  {l}");
            true
        };
        if whole {
            show(&m);
            let sol = fem3d::solve(&m.model(), &m.setup(unknowns.max(m.enough())), &mut say)?;
            table(&m, &sol.f, &sol.s);
            bands(&m, "in 3D", &sol.f, &sol.s);
            last = Some((sol.f, sol.s));
        } else {
            let mut runs = Vec::new();
            for i in 0..=rounds {
                if i > 0 {
                    m = m.corrected_by_arms(&runs);
                    println!("round {i}: corrected, within {:.3} of the solves", m.miss);
                }
                show(&m);
                let mut have = Vec::new();
                if let Some(p) = &keep {
                    let l: Vec<String> = m.dials().iter().map(|v| format!("{v:.4}")).collect();
                    let p = format!("{p}_{i}.dims");
                    // What a run before this one solved of the same copper.
                    if std::fs::read_to_string(&p).is_ok_and(|was| was == l.join(",")) {
                        have = begun(&m, p.trim_end_matches(".dims"))?;
                        for (k, r) in have.iter().enumerate() {
                            println!("  band {}: {} points are there already", k + 1, r.1.len());
                        }
                    }
                    std::fs::write(&p, l.join(",")).map_err(|e| format!("{p}: {e}"))?;
                }
                let r = m.solve_arms(unknowns, &have, &mut say, &mut |k, r| {
                    let Some(p) = &keep else {
                        return Ok(());
                    };
                    if !r.0.slopes.is_empty() {
                        let p = format!("{p}_{i}_{}.slopes", k + 1);
                        std::fs::write(&p, r.0.slopes_text()).map_err(|e| format!("{p}: {e}"))?;
                    }
                    let p = format!("{p}_{i}_{}.s2p", k + 1);
                    std::fs::write(&p, r.0.touchstone(&r.1, &r.2)).map_err(|e| format!("{p}: {e}"))
                })?;
                let (f, s) = seen(&m, &r)?;
                runs.push(r);
                last = Some((f, s));
            }
        }
    } else {
        show(&m);
    }
    let far = m.setup(0).sweep.last().copied().unwrap_or(1.0);
    let own: Vec<f64> = (1..=600).map(|i| far * f64::from(i) / 600.0).collect();
    let (f, s) = last.unwrap_or_else(|| (own.clone(), m.sweep(&own, true)));
    let write = |p: &str, text: String| -> Result<(), String> {
        std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
        Ok(())
    };
    if let Some(p) = csv {
        let n = m.arms.len() + 1;
        let mut o = String::from("GHz");
        for i in 0..n {
            for j in 0..=i {
                o += &format!(",S{}{} dB,deg", i + 1, j + 1);
            }
        }
        o.push('\n');
        for (f, s) in f.iter().zip(&s) {
            o += &format!("{f:.6}");
            for i in 0..n {
                for j in 0..=i {
                    let v = s[i * n + j];
                    o += &format!(
                        ",{:.4},{:.3}",
                        db(v.re, v.im),
                        v.im.atan2(v.re).to_degrees()
                    );
                }
            }
            o.push('\n');
        }
        write(p, o)?;
    }
    if let Some(p) = snp {
        write(p, m.touchstone(&f, &s))?;
    }
    if let Some(p) = html {
        write(p, trace_core::view3d::html(&m.model(), m.label()))?;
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
    Ok(())
}

/// The points kept of each arm by a solve that was stopped.
fn begun(m: &Made, name: &str) -> Result<Vec<Run>, String> {
    let mut out = Vec::new();
    for k in 0..m.arms.len() {
        let of = (m.alone(k).as_solver()).ok_or("The field solver gave no answer.")?;
        let mut run = (of, vec![], vec![]);
        let p = format!("{name}_{}.s2p", k + 1);
        if std::path::Path::new(&p).exists() {
            let n = trace_core::touchstone::read(std::path::Path::new(&p))?;
            let t = std::fs::read_to_string(format!("{name}_{}.slopes", k + 1));
            run.0.read_slopes(&t.unwrap_or_default())?;
            // (A stop between the two files: the point without slopes again.)
            (run.1, run.2) = (n.f.iter().copied().zip(from_network(&n, 2)?))
                .filter(|(f, _)| run.0.slopes.iter().any(|s| (s.0 - f).abs() < 1e-6))
                .unzip();
            let f = run.1.clone();
            (run.0.slopes).retain(|s| f.iter().any(|f| (f - s.0).abs() < 1e-6));
        }
        out.push(run);
    }
    Ok(out)
}

fn db(re: f64, im: f64) -> f64 {
    20.0 * re.hypot(im).max(1e-9).log10()
}

fn show(m: &Made) {
    println!("{}", m.label());
    for (k, v) in m.sizes() {
        println!("  {k:<22} {v}");
    }
    let l: Vec<String> = m.dials().iter().map(|v| format!("{v:.3}")).collect();
    println!("  dims={}", l.join(","));
    let far = m.setup(0).sweep.last().copied().unwrap_or(1.0);
    let f: Vec<f64> = (1..=1500).map(|i| far * f64::from(i) / 1500.0).collect();
    bands(m, "calculated", &f, &m.sweep(&f, true));
    for w in m.warnings() {
        println!("  ! {w}");
    }
}

fn bands(m: &Made, how: &str, f: &[f64], s: &[S]) {
    for ((b, w), p) in (m.ask.bands.iter().zip(m.worst(f, s))).zip(m.phases(f, s)) {
        println!(
            "  {:.3} to {:.3} GHz, {how}: reflection {:.1} dB, loss {:.2} dB, the other outputs {:.0} dB down",
            b.lo, b.hi, w[0], w[1], w[2]
        );
        println!(
            "    delay {:.2} to {:.2} ns, phase within {:.0} degrees of a straight line",
            p[0], p[1], p[2]
        );
    }
}

fn table(m: &Made, f: &[f64], s: &[S]) {
    let n = m.arms.len() + 1;
    let own = m.sweep(f, true);
    println!("  GHz: S11 S21 S31 ... in 3D (calculated), dB");
    for ((f, s), o) in f.iter().zip(s).zip(&own) {
        print!("  {f:6.3}");
        for i in 0..n {
            let d = |v: &S| db(v[i * n].re, v[i * n].im);
            print!("  {:7.1} ({:6.1})", d(s), d(o));
        }
        println!();
    }
}

/// Each arm's solve beside its calculation, and what they make together.
fn seen(m: &Made, runs: &[Run]) -> Result<(Vec<f64>, Vec<S>), String> {
    for r in runs {
        let b = &r.0.ask.bands[0];
        println!("  band {:.3} to {:.3} GHz alone:", b.lo, b.hi);
        table(&r.0, &r.1, &r.2);
    }
    let far = m.setup(0).sweep.last().copied().unwrap_or(1.0);
    let f: Vec<f64> = (1..=1000).map(|i| far * f64::from(i) / 1000.0).collect();
    let (s, miss) = m
        .as_solved(runs, &f)
        .ok_or("The field solver gave no answer.")?;
    bands(m, "as the 3D solves show it", &f, &s);
    println!("  (the solves are explained within {miss:.3}, S as a size, rms)");
    let (at, whole) = (m.joined(runs)).ok_or("The field solver gave no answer.")?;
    println!("  the solved arms themselves, joined: GHz, S11 S21 S31 ... dB");
    let n = m.arms.len() + 1;
    for (f, s) in at.iter().zip(&whole) {
        let l: Vec<String> = (0..n)
            .map(|i| format!("{:6.1}", db(s[i * n].re, s[i * n].im)))
            .collect();
        println!("  {f:6.3}  {}", l.join(" "));
    }
    Ok((f, s))
}
