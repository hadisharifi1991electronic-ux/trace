//! `trace optimize sma samtec|amphenol ...`: an SMA standing on a
//! four-layer board matched to its line.

use trace_core::antenna::S11Goal;
use trace_core::edgelaunch::{self, Plan, Trial};
use trace_core::optimize::Method;
use trace_core::standsma::{StandSma, AMPHENOL, SAMTEC};
use trace_core::{fem3d::Setup, hfss};

pub const HELP: &str = "trace optimize sma samtec|amphenol [band=LO:HI] [goal=DB] [budget=N] [maxdof=N]
    [measured=file.s2p] [vary=KEY[:LO:HI[:STEP]],...] [KEY=mm ...] [csv=] [hfss=file.py] [html=] [board=file.tracepcb|.PcbDoc]
  samtec: SMA-J-P-x-RA-SM1, soldered on top, line on top; amphenol: 132225,
  through the board, line on the bottom. budget=0 only solves it as given.
  measured=file.s2p: S of the launch as given, SMA first, from HFSS or a
  bench: what Trace is off by there corrects every try, on the same mesh.
  measured=file.s2p@w1=0.56,l1=2.3: it was measured with these sizes instead.
  Keys: h1 h2 h3 er1.. tand1.. (from the line's side), w g len pad mouth cut deep far w1 l1 via_r pitch";

fn text(s: &StandSma) -> String {
    (s.offers().iter())
        .filter_map(|v| Some(format!("{}={:.2}", v.key, s.get(&v.key)?)))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn run(which: &str, rest: &[&str]) -> crate::Res {
    let mut s = StandSma::new(match which.to_lowercase().as_str() {
        "samtec" => SAMTEC,
        "amphenol" => AMPHENOL,
        _ => return Err(HELP.into()),
    });
    let mut opts = Vec::new();
    let (mut csv, mut script, mut board, mut html) = (None, None, None, None);
    let mut measured = None;
    for a in rest {
        let (k, v) = a
            .split_once('=')
            .ok_or_else(|| format!("expected key=value, got {a}\n{HELP}"))?;
        match k {
            "csv" => csv = Some(v),
            "hfss" => script = Some(v),
            "board" => board = Some(v),
            "html" => html = Some(v),
            "measured" => measured = Some(v),
            _ if StandSma::KEYS.contains(&k) => {
                let x = v.parse().map_err(|_| format!("{k}: {v} is not a number"))?;
                s.set(k, x);
            }
            _ => opts.push((k, v)),
        }
    }
    s.check()?;
    let mut plan = Plan {
        goals: vec![S11Goal {
            lo: 0.1,
            hi: 8.0,
            db: -20.0,
            weight: 1.0,
        }],
        vary: s.offers(),
        method: Method::Bayes,
        budget: 40,
        // Order 2 starts too coarse for the round pads and openings: it read
        // -21 dB where both orders end at -7. Order 1 settles.
        unknowns: 150_000,
        order: 1,
        seed: 11,
        fine: false,
    };
    for (k, v) in opts {
        crate::plan_option(&mut plan, k, v)?;
    }
    println!("{}", s.sma.name);
    println!(
        "line {:.3} mm, gap {:.2}, on {:.3} mm; S11 at or below {} dB over {}-{} GHz",
        s.w, s.g, s.h[0], plan.goals[0].db, plan.goals[0].lo, plan.goals[0].hi
    );
    let go = |m: &str| {
        if !m.is_empty() {
            eprintln!("  {m}");
        }
        true
    };
    if let Some(m) = measured {
        // The launch it was measured on, where that is not the one given.
        let (m, was) = m.split_once('@').unwrap_or((m, ""));
        let mut that = s.clone();
        for a in was.split(',').filter(|a| !a.is_empty()) {
            let (k, v) = a.split_once('=').ok_or(format!("{a}: key=mm"))?;
            let v = v.parse().map_err(|_| format!("{a}: not a number"))?;
            if !that.set(k, v) {
                return Err(format!("{k}: not known\n{HELP}").into());
            }
        }
        that.check()?;
        let text = std::fs::read_to_string(m).map_err(|e| format!("{m}: {e}"))?;
        let n = trace_core::touchstone::parse(&text, 2)?;
        let s11: Vec<_> = (n.f.iter().zip(&n.s))
            .map(|(f, s)| (*f, trace_core::fem3d::c64::new(s[0].re, s[0].im)))
            .collect();
        let own = that.follow(&s11, &plan.setup(), &go);
        own.map_err(|e| format!("{m}: {e}"))?;
        s.more = that.more;
        println!("  corrected by {m}");
    }
    let worst = |t: &Trial<StandSma>| t.fit.as_ref().map_or(0.0, |f| f.worst[0]);
    let mut n = 0;
    let mut on = |t: &Trial<StandSma>| {
        match &t.error {
            None => println!(
                "{n:3} {}: worst S11 {:.2} dB ({:.0} s)",
                text(&t.launch),
                worst(t),
                t.secs
            ),
            Some(e) => println!("{n:3} {}: {e}", text(&t.launch)),
        }
        n += 1;
    };
    let mut curve = if plan.budget == 0 {
        plan.fine = true;
        let t = edgelaunch::trial(&s, &plan, &go);
        if let Some(e) = t.error {
            return Err(e.into());
        }
        on(&t);
        t.curve
    } else {
        match edgelaunch::run(&s, &plan, &go, &mut on)? {
            None => {
                println!("nothing beat the launch as given");
                Vec::new()
            }
            Some(b) => {
                println!("best: {}", text(&b.best.launch));
                println!(
                    "{}: worst S11 {:.2} dB, {:.2} as given",
                    if s.more.is_empty() {
                        "on a finer mesh"
                    } else {
                        "corrected"
                    },
                    worst(&b.best),
                    worst(&b.given)
                );
                s = b.best.launch;
                b.best.curve
            }
        }
    };
    curve.sort_by(|a, b| a[0].total_cmp(&b[0]));
    if !curve.is_empty() {
        println!("     GHz       S11       S21 (dB)");
    }
    for c in &curve {
        println!("  {:6.2}  {:8.2}  {:8.2}", c[0], c[1], c[2]);
    }
    let put = |p: &str, t: String| std::fs::write(p, t).map_err(|e| format!("{p}: {e}"));
    if let Some(p) = csv {
        let mut t = String::from("GHz,S11_dB,S21_dB\n");
        for c in &curve {
            t += &format!("{:.6},{:.4},{:.4}\n", c[0], c[1], c[2]);
        }
        put(p, t)?;
    }
    if let Some(p) = script {
        let (lo, hi) = (plan.goals[0].lo, plan.goals[0].hi);
        let step = (hi - lo) / 100.0;
        let setup = Setup {
            sweep: (0..=100).map(|i| lo + step * f64::from(i)).collect(),
            max_passes: 14,
            delta_s: 0.01,
            ..plan.setup()
        };
        let e = hfss::script_with(
            &s.model(true)?,
            &setup,
            &format!("Trace: {}", s.sma.name),
            &crate::cavity::named(p),
        );
        put(p, e.script)?;
        for n in e.notes {
            println!("  note: {n}");
        }
    }
    if let Some(p) = html {
        put(p, trace_core::view3d::html(&s.model(true)?, s.sma.name))?;
    }
    if let Some(p) = board {
        let b = s.board();
        if p.to_lowercase().ends_with(".pcbdoc") {
            let d = trace_export::to_altium(&b, p).map_err(|e| e.to_string())?;
            std::fs::write(p, d).map_err(|e| e.to_string())?;
        } else {
            trace_core::file::save(&b, std::path::Path::new(p)).map_err(|e| e.to_string())?;
        }
    }
    for p in [csv, script, board, html].into_iter().flatten() {
        println!("wrote {p}");
    }
    Ok(())
}
