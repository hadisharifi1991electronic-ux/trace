//! `trace matching key=value...`: matching networks for a load over a band.

use trace_core::matching::{design, Ask, End, Made, Style};

pub const HELP: &str = "trace matching lo= hi= (GHz) load=END [source=END, 50]
  END: 25-j30 | series:R,L,C | parallel:R,L,C (ohm, nH, pF, 0 for none) | FILE.s1p[:PORT]
  [style=lumped|lines|both] [parts=N at most] [goal=dB down] [ql= qc= the parts' quality]
  [l=LEAST,GREATEST nH] [c=LEAST,GREATEST pF] [z=LEAST,GREATEST ohm of lines] [e24=yes]
  [er= tand= h= t= rough=: the lines' laminate] [strip=yes]
  [off=PERCENT the values are off by, 5] [pick=N of the list, 1]
  [s2p=FILE: the network picked] [csv=FILE] [z0=ohm of that file]
  [ads=FILE.bat: a double click simulates and draws it in Keysight ADS]";

fn end(v: &str) -> Result<End, String> {
    let (path, port) = match v.rsplit_once(':') {
        Some((p, n)) if n.parse::<usize>().is_ok() => (p, n.parse().unwrap_or(1)),
        _ => (v, 1),
    };
    let p = std::path::Path::new(path);
    let ext = p.extension().unwrap_or_default().to_string_lossy();
    if ext.len() > 2 && ext.to_ascii_lowercase().starts_with('s') && ext.ends_with(['p', 'P']) {
        let n = trace_core::touchstone::read(p)?;
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        return End::from_network(&n, port, &format!("{name} port {port}"));
    }
    End::parse(v)
}

/// A file's name without its ending.
pub fn stem(p: &str) -> String {
    let p = std::path::Path::new(p);
    p.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

pub fn pair(v: &str) -> Option<[f64; 2]> {
    let (a, b) = v.split_once(',')?;
    Some([a.parse().ok()?, b.parse().ok()?])
}

pub fn run(rest: &[&str]) -> Result<(), String> {
    if rest.is_empty() {
        println!("{HELP}");
        return Ok(());
    }
    let mut a = Ask::default();
    let (mut off, mut pick, mut z0) = (5.0, 1usize, 50.0);
    let mut ads = None;
    let (mut s2p, mut csv) = (None, None);
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value"))?;
        let bad = || format!("{k}={v}: not understood");
        let n = || v.parse::<f64>().map_err(|_| bad());
        match k {
            "lo" => a.lo = n()?,
            "hi" => a.hi = n()?,
            "load" => a.load = end(v)?,
            "source" => a.source = end(v)?,
            "style" => {
                let s = Style::ALL.iter().find(|s| s.0 == v);
                a.style = s.ok_or_else(bad)?.1;
            }
            "parts" => a.most = v.parse().map_err(|_| bad())?,
            "goal" => a.goal = n()?.abs(),
            "ql" => a.ql = n()?,
            "qc" => a.qc = n()?,
            "l" => a.l = pair(v).ok_or_else(bad)?,
            "c" => a.c = pair(v).ok_or_else(bad)?,
            "z" => a.z = pair(v).ok_or_else(bad)?,
            "e24" => a.e24 = v == "yes",
            "strip" => a.sub.strip = v == "yes",
            "er" => a.sub.er = n()?,
            "tand" => a.sub.tand = n()?,
            "h" => a.sub.h = n()?,
            "t" => a.sub.t = n()?,
            "rough" => a.sub.rough = n()?,
            "off" => off = n()?,
            "pick" => pick = v.parse().map_err(|_| bad())?,
            "z0" => z0 = n()?,
            "s2p" => s2p = Some(v),
            "csv" => csv = Some(v),
            "ads" => ads = Some(v),
            _ => return Err(format!("{k}: not known\n{HELP}")),
        }
    }
    let all = design(&a)?;
    println!(
        "{} to {}, {} to {} GHz",
        a.source.told(),
        a.load.told(),
        a.lo,
        a.hi
    );
    let limit = a.limit();
    if limit > -100.0 {
        println!(
            "The load's Q is about {:.2}: no network at all keeps the reflection below about {limit:.1} dB over this band.",
            a.load_q()
        );
    }
    println!(
        " #  reflects  through   kept  parts, source to load (kept: of 100, values {off}% off)"
    );
    for (i, m) in all.iter().enumerate() {
        let ([b, g], y) = (m.worst(), m.yields(off / 100.0));
        println!("{:2}  {b:7.1}  {g:7.2}  {:4.0}%  {}", i + 1, y[0], m.name());
    }
    let m: &Made = all
        .get(pick.saturating_sub(1))
        .ok_or("pick: not in the list")?;
    println!("\nNumber {pick}, from the source to the load:");
    for (k, v) in m.sizes() {
        println!("  {k:13} {v}");
    }
    let put = |p: &str, t: String| std::fs::write(p, t).map_err(|e| format!("{p}: {e}"));
    if let Some(p) = s2p {
        put(p, m.touchstone(z0))?;
    }
    if let Some(p) = ads {
        put(p, trace_core::ads::matching(m, &stem(p), z0))?;
    }
    if let Some(p) = csv {
        let mut t = String::from("GHz,reflected dB,through dB,R in,X in\n");
        for a in m.swept() {
            t += &format!(
                "{:.6},{:.4},{:.4},{:.4},{:.4}\n",
                a.f, a.back, a.gain, a.z.re, a.z.im
            );
        }
        put(p, t)?;
    }
    Ok(())
}
