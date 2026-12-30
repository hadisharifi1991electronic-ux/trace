//! `trace matching key=value...`: matching networks for a load over a band.

use trace_core::islands::{Islands, Tuned};
use trace_core::matching::{design, Ask, End, Made, Style};

pub const HELP: &str = "trace matching lo= hi= (GHz) load=END [source=END, 50]
  END: 25-j30 | series:R,L,C | parallel:R,L,C (ohm, nH, pF, 0 for none) | FILE.s1p[:PORT]
  [style=lumped|lines|both] [parts=N at most] [goal=dB down] [ql= qc= the parts' quality]
  [l=LEAST,GREATEST nH] [c=LEAST,GREATEST pF] [z=LEAST,GREATEST ohm of lines] [e24=yes]
  [er= tand= h= t= rough=: the lines' laminate] [strip=yes]
  [off=PERCENT the values are off by, 5] [pick=N of the list, 1]
  [s2p=FILE: the network picked] [csv=FILE] [z0=ohm of that file]
  [ads=FILE.bat: a double click simulates and draws it in Keysight ADS]
  [islands=COLUMNS,ROWS[,LONG,WIDE,GAP mm] or auto: loose copper beside a line]
  [beside=N: the network's part N, from the source; not its longest line]
  [side=one] [real=END: the load as it turned out]
  [join=0,2,1: rows soldered on, column by column from the load, or best]
  [islandcsv=FILE] [islandhfss=FILE.py: that line with its islands]";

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

fn islands(
    m: &Made,
    v: &str,
    (beside, side): (usize, bool),
    real: Option<End>,
    join: &str,
) -> Result<Tuned, String> {
    let part = match beside {
        0 => Tuned::place(m).ok_or("islands: this network has no line (style=lines or both)")?,
        n => (m.parts.len().checked_sub(n)).ok_or("beside: there are fewer parts")?,
    };
    let [w, l] = (m.copper(&m.parts[part])).ok_or("islands: no such line on this laminate")?;
    let mut i = Islands::suiting(w, l);
    if v != "auto" {
        let n: Vec<f64> = v.split(',').filter_map(|x| x.parse().ok()).collect();
        let (Some(c), Some(r)) = (n.first(), n.get(1)) else {
            return Err(format!("islands={v}: COLUMNS,ROWS[,LONG,WIDE,GAP]"));
        };
        (i.cols, i.rows) = (*c as usize, *r as usize);
        for (k, to) in [(2, &mut i.long), (3, &mut i.wide), (4, &mut i.gap)] {
            *to = n.get(k).copied().unwrap_or(*to);
        }
        i.joined = vec![0; i.cols];
    }
    i.both = !side;
    let mut t = Tuned::new(m, part, i)?;
    if let Some(e) = real {
        t.load = e;
    }
    println!(
        "\nIslands beside the line {w:.2} mm wide and {l:.2} long: {} along it, {} rows{}, each {} x {} mm, {} mm apart; the load is {}",
        t.islands.cols,
        t.islands.rows,
        if side { " on one side" } else { " on both sides" },
        t.islands.long,
        t.islands.wide,
        t.islands.gap,
        t.load.told()
    );
    println!(
        "  reflects at worst: {:6.1} dB with no islands",
        t.worst(false)
    );
    println!(
        "                     {:6.1} dB with all of them loose",
        t.worst(true)
    );
    if join == "best" {
        t = t.best();
    } else {
        t.islands.joined = join.split(',').filter_map(|x| x.parse().ok()).collect();
        t.islands.check()?;
    }
    println!(
        "                     {:6.1} dB with these rows joined, column by column from the load: {}",
        t.worst(true),
        (t.islands.joined.iter())
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    );
    Ok(t)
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
    let (mut isl, mut side, mut real, mut join) = (None, false, None, "best");
    let mut beside = 0usize;
    let (mut islcsv, mut islhfss) = (None, None);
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
            "islands" => isl = Some(v),
            "beside" => beside = v.parse().map_err(|_| bad())?,
            "side" => side = v == "one",
            "real" => real = Some(end(v)?),
            "join" => join = v,
            "islandcsv" => islcsv = Some(v),
            "islandhfss" => islhfss = Some(v),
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
    if let Some(v) = isl {
        let t = islands(m, v, (beside, side), real, join)?;
        if let Some(p) = islcsv {
            let mut o = String::from("GHz,no islands dB,open dB,joined dB\n");
            for [f, a, b, c] in t.swept() {
                o += &format!("{f:.6},{a:.3},{b:.3},{c:.3}\n");
            }
            put(p, o)?;
        }
        if let Some(p) = islhfss {
            put(p, t.script(&stem(p))?)?;
        }
    }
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
