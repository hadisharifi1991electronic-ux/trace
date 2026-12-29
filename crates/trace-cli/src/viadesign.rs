//! `trace viadesign`: a via or a pair of them through a stack-up.

use trace_core::fdtd::{self, ViaSetup};
use trace_core::viafield::{self, Want};
use trace_core::{Length, Stackup};

pub const HELP: &str = "trace viadesign FILE|LAYERSxMIL FROM TO [pair=PITCH[:TO]] [drill=] [pad=]
  [gap=least copper to copper, 5] [antipad=the largest] [returns=ground vias at most, 4]
  [ghz=up to, 10] [iso=dB from the next one, 40]
  [beside=how far their traces run side by side at either end, 100] [backdrill=yes] [er=] [df=]
  [away=] [fence=N] (the neighbour in the files; else the nearest that isolates)
  [solve=UNKNOWNS: check in 3D] [csv=] [s4p=] [html=] [hfss=OUT.py]
  Lengths in mil, or with a unit (0.2mm). FILE: a board, or a stack-up as .txt";

/// Drill, pad and antipad of the board's own vias.
type Own = Option<(f64, f64, f64)>;

fn stack(file: &str) -> Result<(Stackup, Own), String> {
    if let Some((n, t)) = file.split_once('x') {
        if let (Ok(n), Ok(t)) = (n.parse(), t.parse()) {
            return Ok((trace_core::newdoc::stackup(n, t), None));
        }
    }
    if file.ends_with(".txt") {
        let t = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        let st = trace_core::stackfile::parse(&t).map_err(|e| format!("{file}: {e}"))?;
        return Ok((st, None));
    }
    let b = crate::board(file).map_err(|e| e.to_string())?;
    let v = fdtd::board_via(&b);
    Ok((b.stackup, v))
}

pub fn run(rest: &[&str]) -> Result<(), String> {
    let [file, from, to, rest @ ..] = rest else {
        println!("{HELP}");
        return Ok(());
    };
    let (st, own) = stack(file)?;
    let geo = trace_core::impedance::layer_geometry(&st);
    let layer = |l: &str| -> Result<u8, String> {
        (l.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .filter(|n| *n < geo.len())
            .or_else(|| geo.iter().position(|g| g.name.eq_ignore_ascii_case(l)))
            .map(|n| n as u8)
            .ok_or_else(|| format!("no copper layer {l} of {}", geo.len()))
    };
    let mut b = ViaSetup::new(layer(from)?, layer(to)?);
    if let Some((d, p, a)) = own {
        (b.drill, b.pad, b.antipad) = (d, p, a);
    }
    let (mut gap, mut most, mut returns, mut ghz, mut iso) = (None, None, 4, 10.0, 40.0);
    let mut beside = 100.0;
    let (mut pitch, mut away, mut fence, mut solve) = (None, None, None, None);
    let (mut csv, mut s4p, mut html, mut py) = (None, None, None, None);
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value"))?;
        let bad = || format!("{k}={v}: not understood");
        let len = |v: &str| Length::parse(v).map(|l| l.mil()).ok_or_else(bad);
        let n = || v.parse::<f64>().map_err(|_| bad());
        match k {
            "pair" => {
                let (a, z) = v.split_once(':').unwrap_or((v, v));
                b.pair = Some(len(a)?);
                pitch = Some([len(a)?, len(z)?]);
            }
            "drill" => b.drill = len(v)?,
            "pad" => b.pad = len(v)?,
            "gap" => gap = Some(len(v)?),
            "antipad" => most = Some(len(v)?),
            "returns" => returns = v.parse().map_err(|_| bad())?,
            "ghz" => ghz = n()?,
            "iso" => iso = n()?,
            "backdrill" => b.backdrill = v == "yes",
            "er" => b.er = Some(n()?),
            "df" => b.df = Some(n()?),
            "beside" => beside = len(v)?,
            "away" => away = Some(len(v)?),
            "fence" => fence = Some(v.parse().map_err(|_| bad())?),
            "solve" => solve = Some(v.parse().map_err(|_| bad())?),
            "csv" => csv = Some(v),
            "s4p" => s4p = Some(v),
            "html" => html = Some(v),
            "hfss" => py = Some(v),
            _ => return Err(format!("{k}: not known\n{HELP}")),
        }
    }
    let mut w = Want::new(b);
    (w.ghz, w.iso, w.returns, w.beside) = (ghz, iso, returns, beside);
    w.gap = gap.unwrap_or(w.gap);
    w.antipad = most.unwrap_or(w.antipad);
    w.pitch = pitch.unwrap_or(w.pitch);
    let d = viafield::design(&st, &w, &|| true)?;
    for (k, v) in d.told() {
        println!("  {k:<20} {v}");
    }
    let q = d.worst;
    println!(
        "\nUp to {ghz} GHz: sent back {:.1} dB, lost {:.2} dB",
        q.back, q.loss
    );
    if let Some(s) = d.drilled {
        println!(
            "Its stub drilled away: sent back {:.1} dB, lost {:.2} dB",
            s.back, s.loss
        );
    }
    println!("\nThe next one, from middle to middle; heard, dB:");
    println!("      mil      mm   no ground between   one via   three");
    for s in &d.near {
        print!("  {:7.0}  {:6.2}", s.away, s.away * 0.0254);
        for n in [0, 1, 3] {
            match s.heard.iter().find(|h| h.0 == n) {
                Some(h) => print!("  {:>10.1}", h.1),
                None => print!("  {:>10}", "-"),
            }
        }
        println!();
    }
    match d.least() {
        Some((a, 0)) => println!("{iso} dB apart from {a:.0} mil on"),
        Some((a, n)) => println!("{iso} dB apart from {a:.0} mil on, with {n} ground vias between"),
        None => println!("None of these is {iso} dB apart: further, or on other layers"),
    }
    let mut near = d.beside();
    if let Some(n) = &mut near {
        if solve.is_some() {
            n.beside = viafield::run_in_3d(&st, &d.setup)?;
        }
        n.away = away.unwrap_or(n.away);
        n.fence = fence.unwrap_or(n.fence);
    }
    let put = |p: &str, t: String| {
        std::fs::write(p, t).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
        Ok::<_, String>(())
    };
    let db = |v: viafield::c64| 20.0 * v.norm().max(1e-9).log10();
    let mut all = d.response(&st, near.as_ref())?;
    if let Some(u) = solve {
        let (m, mut set) = d.in_3d(&st, near.as_ref(), u)?;
        // A few are enough to compare: what a neighbour hears is so little
        // that filling in between them takes a solve at nearly every one.
        set.sweep = (1..=6).map(|i| 0.25 * ghz * f64::from(i)).collect();
        let r = trace_core::fem3d::solve(&m, &set, |l| {
            eprintln!("{l}");
            true
        })?;
        let (grid, np) = (r.f.clone(), r.ports.len());
        println!(
            "\n     GHz   sent back   (3D)   through   (3D)   near end   (3D)   far end   (3D)"
        );
        let f = viafield::Field::new(&st, &d.setup, near.as_ref())?;
        all = grid.iter().map(|g| f.at(*g)).collect();
        for (k, a) in all.iter_mut().enumerate() {
            let s = &r.s[k];
            let at = |i: usize, j: usize| s[i * np + j];
            println!(
                "{:8.2}  {:9.1} {:7.1} {:9.2} {:6.2} {:10.1} {:6.1} {:9.1} {:6.1}",
                a.f,
                db(a.s[0][0]),
                db(at(0, 0)),
                db(a.s[1][0]),
                db(at(1, 0)),
                db(a.s[2][0]),
                db(at(2, 0)),
                db(a.s[3][0]),
                db(at(3, 0)),
            );
            for i in 0..np.min(4) {
                for j in 0..np.min(4) {
                    a.s[i][j] = at(i, j);
                }
            }
        }
    }
    if let Some(p) = csv {
        let mut t = String::from("GHz,S11,S21,S31 near end,S41 far end (dB),S21 phase (deg)\n");
        for a in &all {
            t += &format!(
                "{:.4},{:.3},{:.3},{:.3},{:.3},{:.2}\n",
                a.f,
                db(a.s[0][0]),
                db(a.s[1][0]),
                db(a.s[2][0]),
                db(a.s[3][0]),
                a.s[1][0].arg().to_degrees()
            );
        }
        put(p, t)?;
    }
    if let Some(p) = s4p {
        let z = if d.setup.pair.is_some() { 100.0 } else { 50.0 };
        put(p, viafield::touchstone(&all, 4, z))?;
    }
    if let Some(p) = html {
        let m = trace_core::fem3d::via_near(&st, &d.setup, near.as_ref())?;
        put(p, trace_core::view3d::html(&m, "Vias"))?;
    }
    if let Some(p) = py {
        let name = std::path::Path::new(p).file_stem().unwrap_or_default();
        let e = d.script(&st, near.as_ref(), &name.to_string_lossy())?;
        put(p, e.script)?;
        for n in e.notes {
            println!("  note: {n}");
        }
    }
    Ok(())
}
