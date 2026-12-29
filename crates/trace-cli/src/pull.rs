//! `trace pull MODEL key=value...`: harmonic balance, load pull and an
//! amplifier for power round a transistor.

use crate::matching::pair;
use trace_core::amp::polar;
use trace_core::loadpull::{self, Bench, Bias, Device, Goal, Point};
use trace_core::matching::{self, Style};

pub const HELP: &str = "trace pull MODEL.net|.lib [name=PART: which one in the file]
  [f=GHz, 2.4] [vcc=V, 3] [ic=mA without a signal, 30] [steady=ohm before the base, 0]
  [drive=dBm the source can give, 0] [goal=power|efficiency|both] [rings=N, 7]
  [lo= hi= (GHz): an amplifier for this band] [style=lumped|lines|both] [parts=N, 3]
  [ql= qc=] [l=LEAST,GREATEST nH] [c=LEAST,GREATEST pF] [er= tand= h= t= rough=]
  [pick=N of the list, 1] [csv=FILE: the loads] [sweep=FILE.csv: driven harder and harder]
  [ads=FILE.bat: a double click does the same in Keysight ADS and compares]";

fn row(p: &Point) -> String {
    format!(
        "{:6.1}  {:6.2}  {:6.2}  {:5.1}  {:5.1}  {:6.2}  {:5.1}  {:5.1}  {:5.1}",
        p.drive,
        p.out,
        p.gain,
        p.pae,
        p.efficiency,
        p.ic * 1e3,
        p.back,
        p.harmonics[0],
        p.harmonics[1]
    )
}

const HEAD: &str = " drive     out    gain    PAE   eff.  Ic, mA   back    2nd    3rd (dBm, dB, %)";

pub fn run(rest: &[&str]) -> Result<(), String> {
    let Some((file, rest)) = rest.split_first() else {
        println!("{HELP}");
        return Ok(());
    };
    let (mut name, mut csv, mut swept, mut ads) = (None, None, None, None);
    let (mut f, mut vcc, mut ic, mut steady, mut drive) = (2.4, 3.0, 30.0, 0.0, 0.0);
    let (mut goal, mut rings, mut pick) = (Goal::Both, 7usize, 1usize);
    let (mut lo, mut hi) = (None, None);
    let mut p = matching::Ask {
        most: 3,
        ..Default::default()
    };
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value"))?;
        let bad = || format!("{k}={v}: not understood");
        let n = || v.parse::<f64>().map_err(|_| bad());
        match k {
            "name" => name = Some(v),
            "f" => f = n()?,
            "vcc" => vcc = n()?,
            "ic" => ic = n()?,
            "steady" => steady = n()?,
            "drive" => drive = n()?,
            "goal" => goal = Goal::ALL.iter().find(|g| g.0 == v).ok_or_else(bad)?.1,
            "rings" => rings = v.parse().map_err(|_| bad())?,
            "pick" => pick = v.parse().map_err(|_| bad())?,
            "lo" => lo = Some(n()?),
            "hi" => hi = Some(n()?),
            "style" => p.style = Style::ALL.iter().find(|s| s.0 == v).ok_or_else(bad)?.1,
            "parts" => p.most = v.parse().map_err(|_| bad())?,
            "ql" => p.ql = n()?,
            "qc" => p.qc = n()?,
            "l" => p.l = pair(v).ok_or_else(bad)?,
            "c" => p.c = pair(v).ok_or_else(bad)?,
            "er" => p.sub.er = n()?,
            "tand" => p.sub.tand = n()?,
            "h" => p.sub.h = n()?,
            "t" => p.sub.t = n()?,
            "rough" => p.sub.rough = n()?,
            "csv" => csv = Some(v),
            "ads" => ads = Some(v),
            "sweep" => swept = Some(v),
            _ => return Err(format!("{k}: not known\n{HELP}")),
        }
    }
    if let (Some(a), Some(b)) = (lo, hi) {
        (p.lo, p.hi) = (a, b);
        f = p.mid();
    }
    let put = |p: &str, t: String| std::fs::write(p, t).map_err(|e| format!("{p}: {e}"));
    let d = Device::read(std::path::Path::new(file), name)?;
    let b = Bench::new(d, Bias { vcc, ic: ic * 1e-3 }, f, steady)?;
    println!(
        "{}: {vcc} V, {ic} mA (base supply {:.6} V), {f:.4} GHz",
        b.device.name, b.vbb
    );
    println!("Small signals:\n     GHz      K      mu   gain, dB");
    for (f, s) in b.small(&[0.1, 0.3, 1.0, f, 5.0, 8.0])? {
        println!(
            "{f:8.3} {:6.2}  {:6.3}   {:5.1} {}",
            trace_core::amp::k(&s),
            trace_core::amp::mu(&s),
            trace_core::amp::most(&s),
            if trace_core::amp::mu(&s) > 1.0 {
                ""
            } else {
                "(some loads make it oscillate)"
            }
        );
    }
    let q = b.load_pull(drive, goal, rings)?;
    println!(
        "\nLoad pull at {drive} dBm, {} loads; source {:.1} {:+.1}j ohm",
        q.tried.len(),
        q.source.re,
        q.source.im
    );
    println!("                    load, ohm      about 50 ohm   {HEAD}");
    for ((g, p), what) in q
        .best
        .iter()
        .zip(["most power", "most efficiency", "chosen"])
    {
        let z = loadpull::ohm(*g);
        println!(
            "  {what:16} {:5.1} {:+5.1}j   {:16} {}",
            z.re,
            z.im,
            polar(*g),
            row(p)
        );
    }
    if let Some(p) = csv {
        let mut t = String::from("load re,load im,out dBm,gain dB,PAE %,Ic mA\n");
        for (g, p) in &q.tried {
            t += &format!(
                "{:.6},{:.6},{:.4},{:.4},{:.4},{:.4}\n",
                g.re,
                g.im,
                p.out,
                p.gain,
                p.pae,
                p.ic * 1e3
            );
        }
        put(p, t)?;
    }
    let drives: Vec<f64> = (-20..=(drive.ceil() as i32 + 6)).map(f64::from).collect();
    let table = |t: &[Point]| {
        println!("{HEAD}");
        for p in t.iter().filter(|p| (p.drive as i32) % 4 == 0) {
            println!("{}", row(p));
        }
        if let Some([d, o]) = loadpull::compression(t) {
            println!("1 dB compressed at {d:.1} dBm in, {o:.1} dBm out");
        }
    };
    let (Some(_), Some(_)) = (lo, hi) else {
        let ends = [
            loadpull::Side::ohm(q.source),
            loadpull::Side::gamma(q.best[2].0),
        ];
        println!("\nDriven harder and harder:");
        table(&b.sweep(&ends[0], &ends[1], &drives)?);
        return Ok(());
    };
    let all = loadpull::design(&q, &p)?;
    println!("\n{} to {} GHz, least in the band at {drive} dBm\n #     out    PAE   back  input | output, source to load", p.lo, p.hi);
    for (i, m) in all.iter().enumerate() {
        let mut w = [f64::MAX, f64::MAX, f64::MIN];
        for f in [p.lo, p.mid(), p.hi] {
            let q = m.sweep(f, &[drive])?[0];
            w = [w[0].min(q.out), w[1].min(q.pae), w[2].max(q.back)];
        }
        println!(
            "{:2}  {:6.2}  {:5.1}  {:5.1}  {} | {}{}",
            i + 1,
            w[0],
            w[1],
            w[2],
            m.input.name(),
            m.output.name(),
            match m.oscillates()? {
                Some(f) => format!("   OSCILLATES near {f:.3} GHz"),
                None => String::new(),
            }
        );
    }
    let m = all
        .get(pick.saturating_sub(1))
        .ok_or("pick: not in the list")?;
    if let Some(f) = m.oscillates()? {
        eprintln!("Number {pick} oscillates by itself near {f:.3} GHz: try more of steady=, or another one.");
    }
    println!("\nNumber {pick}, from the source to the load:");
    for (name, side) in [("Input", &m.input), ("Output", &m.output)] {
        println!("  {name}");
        for (k, v) in side.sizes() {
            println!("    {k:13} {v}");
        }
    }
    let t = m.sweep(f, &drives)?;
    table(&t);
    if let Some(at) = ads {
        let grid = loadpull::grid(0.8, 4);
        let source = loadpull::Side::ohm(q.source);
        let loads: Vec<_> = (grid.iter().zip(b.pull(&source, drive, &grid)))
            .filter_map(|(g, p)| Some((*g, p.ok()?)))
            .collect();
        let mut by = Vec::new();
        for f in [p.lo, f, p.hi] {
            by.push((f, m.sweep(f, &drives)?));
        }
        let name = crate::matching::stem(at);
        put(at, trace_core::ads::pull(m, &loads, &by, &name))?;
    }
    if let Some(p) = swept {
        let mut o = String::from("drive dBm,out dBm,gain dB,PAE %,Ic mA,back dB\n");
        for p in &t {
            o += &format!(
                "{},{:.4},{:.4},{:.4},{:.4},{:.3}\n",
                p.drive,
                p.out,
                p.gain,
                p.pae,
                p.ic * 1e3,
                p.back
            );
        }
        put(p, o)?;
    }
    Ok(())
}
