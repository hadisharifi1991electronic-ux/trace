//! `trace amp DEVICE.s2p key=value...`: how stable a transistor is, what
//! gain and noise it can have, and an amplifier round it.

use crate::matching::{pair, stem};
use trace_core::amp::{self, Ask, Device, Place};
use trace_core::matching::{said, Style};

pub const HELP: &str = "trace amp DEVICE.s2p [f=GHz,GHz,...: what it can do there]
  [steady=PLACE,OHM: a resistor; PLACE: series-in | shunt-in | series-out | shunt-out]
  [lo= hi= (GHz): an amplifier for this band]
  [give=dB of gain given up for less noise, 0] [in=dB down, 15] [out=dB down, 15]
  [gain=dB wanted] [noise=dB wanted] [parts=N at most on each side, 3]
  [style=lumped|lines|both] [ql= qc=] [l=LEAST,GREATEST nH] [c=LEAST,GREATEST pF]
  [z=LEAST,GREATEST ohm] [er= tand= h= t= rough=: the lines' laminate]
  [pick=N of the list, 1] [s2p=FILE] [csv=FILE]
  [ads=FILE.bat: a double click simulates and draws it in Keysight ADS]";

pub fn run(rest: &[&str]) -> Result<(), String> {
    let Some((file, rest)) = rest.split_first() else {
        println!("{HELP}");
        return Ok(());
    };
    let mut d = Device::read(std::path::Path::new(file))?;
    let mut a = Ask::default();
    let (mut lo, mut hi, mut pick) = (None, None, 1usize);
    let mut ads = None;
    let (mut s2p, mut csv, mut look) = (None, None, Vec::new());
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value"))?;
        let bad = || format!("{k}={v}: not understood");
        let n = || v.parse::<f64>().map_err(|_| bad());
        let p = &mut a.parts;
        match k {
            "f" => look = v.split(',').filter_map(|v| v.parse().ok()).collect(),
            "steady" => {
                let (w, o) = v.split_once(',').ok_or_else(bad)?;
                let w = Place::ALL.iter().find(|p| p.0 == w).ok_or_else(bad)?.1;
                let o = o.parse::<f64>().ok().filter(|o| *o > 0.0);
                d = d.with(w, o.ok_or_else(bad)?);
            }
            "lo" => lo = Some(n()?),
            "hi" => hi = Some(n()?),
            "give" => a.give = n()?.max(0.0),
            "in" => a.back[0] = n()?.abs(),
            "out" => a.back[1] = n()?.abs(),
            "gain" => a.gain = Some(n()?),
            "noise" => a.noise = Some(n()?),
            "parts" => p.most = v.parse().map_err(|_| bad())?,
            "style" => {
                let s = Style::ALL.iter().find(|s| s.0 == v);
                p.style = s.ok_or_else(bad)?.1;
            }
            "ql" => p.ql = n()?,
            "qc" => p.qc = n()?,
            "l" => p.l = pair(v).ok_or_else(bad)?,
            "c" => p.c = pair(v).ok_or_else(bad)?,
            "z" => p.z = pair(v).ok_or_else(bad)?,
            "er" => p.sub.er = n()?,
            "tand" => p.sub.tand = n()?,
            "h" => p.sub.h = n()?,
            "t" => p.sub.t = n()?,
            "rough" => p.sub.rough = n()?,
            "pick" => pick = v.parse().map_err(|_| bad())?,
            "s2p" => s2p = Some(v),
            "csv" => csv = Some(v),
            "ads" => ads = Some(v),
            _ => return Err(format!("{k}: not known\n{HELP}")),
        }
    }
    if look.is_empty() {
        look = match (lo, hi) {
            (Some(a), Some(b)) => vec![a, 0.5 * (a + b), b],
            _ => {
                d.f.iter()
                    .step_by(d.f.len().div_ceil(16))
                    .copied()
                    .collect()
            }
        };
    }
    println!("{}, {} ohm", d.name, d.z0);
    println!("     GHz       K      mu  gain, dB          least noise, dB, from a source of");
    for f in &look {
        let s = d.at(*f);
        let (mu, most) = (amp::mu(&s), amp::most(&s));
        let what = if mu > 1.0 { "at most" } else { "once stable" };
        let n = d.noise_at(*f).map_or(String::new(), |n| {
            format!("{:.2}  {}", 10.0 * n.least.log10(), amp::polar(n.best))
        });
        println!(
            "{f:8.3} {:7.3} {mu:7.3}  {most:5.1} {what:11}  {n}",
            amp::k(&s)
        );
        if let Some([g, l]) = amp::matched(&s) {
            println!(
                "         matched on both sides: source {}, load {}",
                amp::polar(g),
                amp::polar(l)
            );
        }
    }
    let (mu, at) = d.worst();
    if mu > 1.0 {
        println!("Stable with any passive source and load, all over its data (least mu {mu:.3} at {at} GHz).");
    } else {
        println!("Some sources or loads make it oscillate (least mu {mu:.3} at {at} GHz). One resistor that prevents it:");
        let mid = look[look.len() / 2];
        for r in d.steadied() {
            let e = d.with(r.place, r.ohm);
            let n = (e.noise_at(mid)).map_or(String::new(), |n| {
                format!(", least noise {:.2} dB", 10.0 * n.least.log10())
            });
            let code = Place::ALL.iter().find(|p| p.1 == r.place);
            println!(
                "  {:24} {:>6} ohm: at {mid} GHz {:.1} dB of gain{n}   (steady={},{})",
                r.place.label(),
                said(r.ohm),
                amp::most(&e.at(mid)),
                code.map_or("", |c| c.0),
                said(r.ohm)
            );
        }
    }
    let (Some(lo), Some(hi)) = (lo, hi) else {
        return Ok(());
    };
    (a.lo, a.hi) = (lo, hi);
    let all = amp::design(&d, &a)?;
    println!(
        "\n{lo} to {hi} GHz\n #   gain  in, dB  out, dB  noise  input | output, source to load"
    );
    for (i, m) in all.iter().enumerate() {
        let ([g, x, y], n) = m.worst();
        let n = n.map_or("    -".into(), |n| format!("{n:5.2}"));
        println!(
            "{:2}  {g:5.1}  {x:6.1}   {y:6.1}  {n}  {} | {}",
            i + 1,
            m.input.name(),
            m.output.name()
        );
    }
    let m = (all.get(pick.saturating_sub(1))).ok_or("pick: not in the list")?;
    println!("\nNumber {pick}, from the source to the load:");
    for (name, side) in [("Input", &m.input), ("Output", &m.output)] {
        println!("  {name}");
        for (k, v) in side.sizes() {
            println!("    {k:13} {v}");
        }
    }
    let put = |p: &str, t: String| std::fs::write(p, t).map_err(|e| format!("{p}: {e}"));
    if let Some(p) = s2p {
        put(p, m.touchstone())?;
    }
    if let Some(p) = ads {
        put(p, trace_core::ads::amplifier(m, &stem(p)))?;
    }
    if let Some(p) = csv {
        let mut t = String::from("GHz,gain dB,input dB,output dB,noise dB,mu\n");
        for q in m.swept() {
            let [g, i, o] = q.told();
            let n = q.noise.map_or(String::new(), |n| format!("{n:.4}"));
            t += &format!("{:.6},{g:.4},{i:.4},{o:.4},{n},{:.4}\n", q.f, amp::mu(&q.s));
        }
        put(p, t)?;
    }
    Ok(())
}
