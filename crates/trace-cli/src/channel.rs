//! `trace channel FILE key=value...`: the eye and the TDR of a part known by
//! its S-parameters.

use trace_core::channel::Channel;
use trace_core::eye::EyeSetup;

pub const HELP: &str = "trace channel FILE.s2p|FILE.s4p [gbps=25] [pam4=yes]
  [swing=VOLTS, 0.8] [rise=PS 20 to 80 %, 30 % of a symbol] [eq=best]
  [svg=FILE: the eye] [tdr=FILE.csv]";

pub fn run(args: &[&str]) -> Result<(), String> {
    let [file, rest @ ..] = args else {
        println!("{HELP}");
        return Ok(());
    };
    let (mut gbps, mut best) = (25.0, false);
    let (mut svg, mut tdr) = (None, None);
    let mut s = EyeSetup::default();
    for a in rest {
        let (k, v) = a.split_once('=').ok_or(format!("{a}: key=value"))?;
        let num = || v.parse::<f64>().map_err(|_| format!("{a}: not a number"));
        match k {
            "gbps" => gbps = num()?,
            "swing" => s.amplitude = num()?,
            "rise" => s.rise_ps = num()?,
            "pam4" => s.pam4 = v == "yes" || v == "1",
            "eq" => best = v == "best",
            "svg" => svg = Some(v),
            "tdr" => tdr = Some(v),
            _ => return Err(format!("{a}: not known\n{HELP}")),
        }
    }
    let n = trace_core::touchstone::read(std::path::Path::new(file))?;
    let c = Channel::from_file(&n, file)?;
    println!("{file}: data into {}, the eye at {}", c.ends[1], c.ends[0]);
    for (second, end) in [false, true].into_iter().zip(&c.ends) {
        let t = c.tdr(second, 0.0);
        println!(
            "TDR from {end}: {:.1} to {:.1} ohm in {:.0}, edge {:.1} ps, delay {:.1} ps",
            t.low,
            t.high,
            c.z,
            t.rise,
            c.delay()
        );
    }
    if best {
        let q = c.equalise(gbps, &s)?;
        s.eq = q.eq;
        println!("{}", s.eq.describe(if s.pam4 { gbps / 2.0 } else { gbps }));
    }
    let e = c.eye(gbps, &s, false)?;
    print!("{}", e.summary());
    let put = |p: &str, t: String| std::fs::write(p, t).map_err(|e| format!("{p}: {e}"));
    if let Some(p) = svg {
        put(p, e.svg(file))?;
    }
    if let Some(p) = tdr {
        let (a, b) = (c.tdr(false, 0.0), c.tdr(true, 0.0));
        let mut o = format!("ps,ohm from {},ps,ohm from {}\n", c.ends[0], c.ends[1]);
        for k in 0..a.t.len() {
            let v = [a.t[k], a.z[k], b.t[k], b.z[k]].map(|v| format!("{v:.3}"));
            o += &(v.join(",") + "\n");
        }
        put(p, o)?;
    }
    Ok(())
}
