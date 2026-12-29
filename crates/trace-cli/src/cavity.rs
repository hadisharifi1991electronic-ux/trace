//! `trace filter cavity-box ...`: a comb-line filter in a milled box, two
//! rows of posts with a tuning screw each.

use trace_core::fem3d::{c64, Setup};
use trace_core::filter::{Band, Shape};
use trace_core::filter_box::{BoxFilter, BoxSpec, View};
use trace_core::{hfss, touchstone, view3d};

pub const HELP: &str = "trace filter cavity-box lo= hi= (GHz) [order=N] [ripple=dB]
    [side= high= wall= post= bore= screw= wire= (mm)] [sigma=] [rough=]
    [solve=UNKNOWNS a post] [csv=] [step=file.step] [html=] [hfss=file.py]
    [ports=file.py: a script with a port at every post] [measured=its .sNp]
    [save=sizes.txt] [sizes=that file: this box, not a new search]
    [corner=mm: the cutter's radius in the cavities' corners]
    [hole=mm: round the wire through the outer wall, to an SMA jack; 50: 50 ohm]
    [skin=mm: the outer wall]
    [like=ROUNDS: sizes= is right with square corners and ideal ports; find
     what this box needs to work the same (1: one look, corrected once)]";

pub fn run(rest: &[&str]) -> crate::Res {
    let mut kv = std::collections::BTreeMap::new();
    for a in rest {
        let (k, v) = a
            .split_once('=')
            .ok_or_else(|| format!("{a}: key=value\n{HELP}"))?;
        kv.insert(k, v);
    }
    let mut band = Band {
        shape: Shape::Chebyshev(0.0436),
        order: 5,
        lo: 0.0,
        hi: 0.0,
    };
    let num = |k: &str, v: &str| v.parse::<f64>().map_err(|_| format!("{k}={v}: a number"));
    let (lo, hi) = (kv.remove("lo"), kv.remove("hi"));
    let (Some(lo), Some(hi)) = (lo, hi) else {
        return Err(HELP.into());
    };
    (band.lo, band.hi) = (num("lo", lo)?, num("hi", hi)?);
    if band.lo <= 0.0 || band.hi <= band.lo {
        return Err("the band must run upwards from above 0".into());
    }
    if let Some(v) = kv.remove("order") {
        band.order = num("order", v)? as usize;
    }
    if let Some(v) = kv.remove("ripple") {
        band.shape = Shape::Chebyshev(num("ripple", v)?);
    }
    let mut s = BoxSpec::new(band);
    for (k, to) in [
        ("side", &mut s.side),
        ("high", &mut s.high),
        ("wall", &mut s.wall),
        ("post", &mut s.post),
        ("bore", &mut s.bore),
        ("screw", &mut s.screw),
        ("wire", &mut s.wire),
        ("sigma", &mut s.sigma),
        ("rough", &mut s.rough),
        ("corner", &mut s.corner),
        ("hole", &mut s.hole),
        ("skin", &mut s.skin),
    ] {
        if let Some(v) = kv.remove(k) {
            *to = num(k, v)?;
        }
    }
    if s.hole == 50.0 {
        s.hole = s.hole_50();
    }
    let like = kv.remove("like").map_or(Ok(0.0), |v| num("like", v))? as usize;
    let unknowns = kv
        .remove("solve")
        .map_or(Ok(40_000.0), |v| num("solve", v))? as usize;
    let mut take = |k: &str| kv.remove(k);
    let (csv, step, html) = (take("csv"), take("step"), take("html"));
    let (sizes, save) = (take("sizes"), take("save"));
    let (script, ports, measured) = (take("hfss"), take("ports"), take("measured"));
    if let Some(k) = kv.keys().next() {
        return Err(format!("{k}: not known\n{HELP}").into());
    }
    let mut say = |l: &str| {
        if l.starts_with("round") {
            println!("  {l}");
        } else if !l.is_empty() {
            eprintln!("    {l}");
        }
        true
    };
    let mut p = if let Some(f) = sizes {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
        let mut p = BoxFilter::of_sizes(s, &text)?;
        p.check()?;
        if like > 0 {
            let mut right = p.clone();
            (right.spec.corner, right.spec.hole) = (0.0, 0.0);
            p.follow(&right, like, unknowns, &mut say)?;
        }
        p
    } else {
        let mut p = BoxFilter::design(s, unknowns, &mut say)?;
        p.tune(unknowns, &mut say)?;
        p.check()?;
        p
    };
    let mut curve = p.clone();
    if let Some(m) = measured {
        let text = std::fs::read_to_string(m).map_err(|e| format!("{m}: {e}"))?;
        let n = touchstone::parse(&text, band.order + 2)?;
        let s: Vec<Vec<c64>> = (n.s.iter())
            .map(|s| s.iter().map(|v| c64::new(v.re, v.im)).collect())
            .collect();
        p.see(n.f.clone(), &s)?;
        p.loaded();
        show(&p);
        println!("  As the screws stand:");
        for i in -6..=6 {
            let x = band.f0() + (band.hi - band.lo) * f64::from(i) / 8.0;
            let [a, b] = p.as_set(x);
            println!("    {x:.4} GHz  S11 {a:7.2} dB  S21 {b:7.2} dB");
        }
        // The curve asked for is of what was measured, its screws tuned.
        curve = p.clone();
        let t = p.correct();
        println!("Corrected by {m}: screws turned by up to {t:.3} mm");
    }
    show(&p);
    if let Some(f) = csv {
        let mut t = String::from("GHz,S11 dB,S21 dB\n");
        let (f0, w) = (band.f0(), band.hi - band.lo);
        for i in -200..=200 {
            let x = f0 + w * f64::from(i) / 80.0;
            let [a, b] = curve.response(x);
            t += &format!("{x:.6},{a:.4},{b:.4}\n");
        }
        put(f, t.as_bytes())?;
    }
    if let Some(f) = save {
        put(f, p.sizes().as_bytes())?;
    }
    let title = "Trace: cavity filter";
    if let Some(f) = step {
        put(f, &p.step_file("Cavity filter"))?;
    }
    if let Some(f) = html {
        put(f, view3d::html(&p.model(View::Made), title).as_bytes())?;
    }
    let each = p.setup(unknowns * band.order);
    if let Some(f) = ports {
        let mut setup = each.clone();
        let (a, b) = (setup.sweep[0], setup.sweep[2]);
        // (Smooth with every post held by its port: a few frequencies, one
        // to settle at. Nine and three took HFSS a day.)
        setup.delta_s = 0.002;
        setup.sweep = (0..=4).map(|i| a + (b - a) * f64::from(i) / 4.0).collect();
        put(
            f,
            p.script(View::Ports, &setup, title, &named(f))
                .script
                .as_bytes(),
        )?;
    }
    if let Some(f) = script {
        let (f0, w) = (band.f0(), band.hi - band.lo);
        let setup = Setup {
            sweep: (-100..=100).map(|i| f0 + w * f64::from(i) / 50.0).collect(),
            // (Not 201 solves of their own.)
            interp_tol: 0.005,
            also: vec![band.lo, band.hi],
            delta_s: 0.01,
            ..each
        };
        put(
            f,
            p.script(View::Made, &setup, title, &named(f))
                .script
                .as_bytes(),
        )?;
    }
    Ok(())
}

/// A script that solves at once, its Touchstone file named after it.
pub fn named(path: &str) -> hfss::Options {
    let name = std::path::Path::new(path).file_stem();
    hfss::Options {
        run: true,
        name: format!("HFSS_{}", name.unwrap_or_default().to_string_lossy()),
        ..Default::default()
    }
}

fn put(p: &str, t: &[u8]) -> crate::Res {
    std::fs::write(p, t).map_err(|e| format!("{p}: {e}"))?;
    println!("wrote {p}");
    Ok(())
}

fn show(p: &BoxFilter) {
    let s = &p.spec;
    let list = |v: &[f64]| {
        let v: Vec<String> = v.iter().map(|v| format!("{v:.2}")).collect();
        v.join(", ")
    };
    let [x, y, z] = p.size();
    println!("Cavity filter in a box, {} posts", p.order());
    println!("  Box inside        {x:.2} x {y:.2} x {z:.2} mm");
    println!(
        "  Cavities          {:.2} mm square, walls {:.2} mm",
        s.side, s.wall
    );
    println!(
        "  Posts             dia {:.2}, {:.2} mm long",
        s.post, p.post
    );
    if s.corner > 0.0 {
        println!("  Corners           round, {:.2} mm radius", s.corner);
    }
    if s.hole > 0.0 {
        println!(
            "  Wires' holes      dia {:.2}, through walls of {:.2} mm to an SMA jack",
            s.hole, s.skin
        );
    }
    println!(
        "  Bores in them     dia {:.2}, {:.2} mm deep",
        s.bore,
        p.post - p.floor()
    );
    println!("  Windows           {} mm", list(&p.window));
    println!(
        "  Screws below lid  {} mm (dia {:.2}; tuned on the bench)",
        list(&p.screw),
        s.screw
    );
    println!(
        "  Wires over floor  {} mm (dia {:.2})",
        list(&p.tap),
        s.wire
    );
    println!("  Unloaded Q        about {:.0}", p.q());
    let b = &s.band;
    let (mut most, mut loss) = (f64::MIN, f64::MAX);
    for i in 0..=100 {
        let [a, t] = p.response(b.lo + (b.hi - b.lo) * f64::from(i) / 100.0);
        (most, loss) = (most.max(a), loss.min(-t));
    }
    if let Some(q) = &p.seen {
        println!(
            "  Couplings         {:.4?}, wanted {:.4?}",
            q.k,
            b.couplings()
        );
        println!(
            "  External Q        {:.1?}, wanted {:.1?}",
            q.qe,
            b.external_q()
        );
    }
    // Sizes just corrected have not been solved: no response to tell.
    if loss < 100.0 {
        println!("  Tuned: worst S11 in the band {most:.1} dB, least loss {loss:.2} dB");
    }
}
