//! `trace circuit FILE key=value...`: an RF circuit solved, tuned, tried.

use std::sync::atomic::AtomicBool;
use trace_core::circuit::{Circuit, EXAMPLES};

pub const HELP: &str = "trace circuit FILE.tracerf | example:N [tune=yes] [sold=yes: E24 values]
  [yield=HOW MANY made] [o=FILE.tracerf] [s=FILE.sNp] [csv=FILE] [ads=FILE.bat]
  A line of FILE is a part (KIND NAME NODES... key=value...), or one of
    var NAME 2.2[1..5]     a value parts share; [1..5]: may be tuned; ~5%: off by up to
    sub er= tand= h= t= rough= [strip=yes]     the strips' laminate, mm
    spread r= l= c= (%) w= (mm) er= h= (%)     how far what is made is off
    sweep FROM TO POINTS   GHz
    goal dB(S21) > -1 from 3.8 to 4.2 [weight 2]     also <, and = 90 +- 5
    plot dB(S21)           also ang mag delay vswr re(Z11) im(Z11) k mu gmax";

pub fn run(rest: &[&str]) -> Result<(), String> {
    let Some((file, rest)) = rest.split_first() else {
        println!("{HELP}\n  Parts:");
        for (k, w, l, _) in trace_core::circuit::Kind::ALL {
            let keys: Vec<_> = k
                .keys()
                .iter()
                .map(|k| format!("{}= ({})", k.key, k.unit))
                .collect();
            println!("    {w:8} {l}: {}", keys.join(" "));
        }
        for (i, e) in EXAMPLES.iter().enumerate() {
            println!("  example:{} {}: {}", i + 1, e.0, e.1);
        }
        return Ok(());
    };
    let mut c = match file
        .strip_prefix("example:")
        .and_then(|n| n.parse::<usize>().ok())
    {
        Some(n) => Circuit::parse(
            EXAMPLES.get(n.wrapping_sub(1)).ok_or("no such example")?.2,
            None,
        )?,
        None => {
            let p = std::path::Path::new(file);
            let t = std::fs::read_to_string(p).map_err(|e| format!("{file}: {e}"))?;
            Circuit::parse(&t, p.parent())?
        }
    };
    let (mut out, mut made, mut sold) = (Vec::new(), 0, false);
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value"))?;
        match k {
            "tune" if v == "yes" => {
                c = c.tune(&AtomicBool::new(false), &|_| ())?;
                for (n, v, [a, b]) in c.knobs() {
                    println!("{n} = {v:.4} ({a} to {b})");
                }
            }
            "sold" => sold = v == "yes",
            "yield" => made = v.parse().map_err(|_| format!("yield={v}: a number"))?,
            "o" | "s" | "csv" | "ads" => out.push((k, v)),
            _ => return Err(format!("{k}: unknown\n{HELP}")),
        }
    }
    if sold {
        c = c.sold();
    }
    let p = c.swept()?;
    for (g, (s, f)) in c.goals.iter().zip(c.stands()?) {
        let u = g.what.unit();
        println!(
            "{} {}: {:.2} {u} {} at {f:.3} GHz",
            if s <= 0.0 { "ok   " } else { "short" },
            g.text(),
            s.abs(),
            if s <= 0.0 { "to spare" } else { "short" },
        );
    }
    if !c.plots.is_empty() {
        println!(
            "GHz {}",
            c.plots
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        );
        for p in p.iter().step_by((p.len() / 20).max(1)) {
            let v: Vec<_> = c.plots.iter().map(|m| format!("{:.3}", m.of(p))).collect();
            println!("{:.4} {}", p.f, v.join(" "));
        }
    }
    if made > 0 {
        let y = c.yields(made)?;
        println!("Of {} made, {:.1} in 100 keep every goal.", y.n, y.all);
        for (g, y) in c.goals.iter().zip(&y.goals) {
            println!("  {y:5.1} {}", g.text());
        }
        for (n, d) in y.most.iter().take(8) {
            println!("  {n} off as far as it goes costs {d:.2} dB");
        }
    }
    for (k, v) in out {
        let t = match k {
            "o" => c.text(),
            "s" => c.touchstone(&p),
            "ads" => trace_core::ads::circuit(&c, &crate::matching::stem(v))?,
            _ => {
                let head: Vec<_> = c.plots.iter().map(|m| format!("\"{}\"", m.text)).collect();
                let mut t = format!("GHz,{}\n", head.join(","));
                for p in &p {
                    let v: Vec<_> = c.plots.iter().map(|m| m.of(p).to_string()).collect();
                    t += &format!("{},{}\n", p.f, v.join(","));
                }
                t
            }
        };
        std::fs::write(v, t).map_err(|e| format!("{v}: {e}"))?;
        println!("Wrote {v}");
    }
    Ok(())
}
