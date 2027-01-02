//! `trace muxmetal dir=DIR ...`: a multiplexer in metal channels, tuned,
//! each part solved in 3D and corrected. Every step's result goes into DIR
//! as it is done, and what stands there is not done again.

use std::collections::HashMap;
use std::path::Path;
use trace_core::fem3d::{self, c64};
use trace_core::filter_sss::{Channel, THICK};
use trace_core::muxmetal::{Metal, Seen, Step, Tee, Want};

pub const HELP: &str = "trace muxmetal dir=DIR [rounds=2] [solve=60000]
  [html=FILE] [hfss=OUT.py] [csv=FILE: what it is to do, from its parts in 3D]
  Three bands (DC-1.9, 2.1-3.8, 4.2-7.6 GHz) in suspended stripline: tuned, then so many
  times each filter solved in 3D and all tuned again. DIR keeps what is done: start it
  again to go on.";

fn save(p: &Path, text: &str) -> Result<(), String> {
    // (Whole or not at all: a file cut short would be taken for done.)
    let part = p.with_extension("part");
    std::fs::write(&part, text).map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, p).map_err(|e| format!("{}: {e}", p.display()))
}

fn rows(p: &Path) -> Option<Vec<Vec<f64>>> {
    let text = std::fs::read_to_string(p).ok()?;
    (text.lines())
        .map(|l| l.split_whitespace().map(|v| v.parse().ok()).collect())
        .collect()
}

fn line(v: impl IntoIterator<Item = f64>) -> String {
    let v: Vec<String> = v.into_iter().map(|v| v.to_string()).collect();
    v.join(" ") + "\n"
}

/// S over GHz, a line to each.
fn table(f: &[f64], s: &[Vec<c64>]) -> String {
    (f.iter().zip(s))
        .map(|(f, s)| line(std::iter::once(*f).chain(s.iter().flat_map(|v| [v.re, v.im]))))
        .collect()
}

fn untable(rows: &[Vec<f64>]) -> (Vec<f64>, Vec<Vec<c64>>) {
    let s = |r: &Vec<f64>| r[1..].chunks(2).map(|p| c64::new(p[0], p[1])).collect();
    (
        rows.iter().map(|r| r[0]).collect(),
        rows.iter().map(s).collect(),
    )
}

fn say(title: &str, worst: &[[f64; 4]]) {
    println!("{title}");
    for (k, b) in worst.iter().enumerate() {
        println!(
            "  band {}: S11 {:6.1} dB, loss {:.2} dB at worst, {:.2} dB middle, shut {:6.1} dB",
            k + 1,
            b[0],
            b[1],
            b[2],
            b[3]
        );
    }
}

/// The junctions so much of the way from a point to their own.
fn part(t: &Tee, q: f64) -> Tee {
    let one = |i: usize, s: &c64| {
        let p = if i.is_multiple_of(4) {
            -1.0 / 3.0
        } else {
            2.0 / 3.0
        };
        let turned = *s * c64::new(f64::signum(p), 0.0);
        let g = (p.abs() + q * (s.norm() - p.abs())) * f64::signum(p);
        let a = q * turned.im.atan2(turned.re);
        c64::new(g * a.cos(), g * a.sin())
    };
    Tee {
        f: t.f.clone(),
        s: (t.s.iter())
            .map(|s| s.iter().enumerate().map(|(i, v)| one(i, v)).collect())
            .collect(),
    }
}

/// The whole in one housing: the picture, the HFSS script, and what it is to
/// do there.
fn give(m: &Metal, [html, hfss, csv]: [Option<&str>; 3], seen: &[Seen]) -> Result<(), String> {
    let drawn = m.drawn();
    let h = drawn.housing();
    let mm = [0, 1, 2].map(|k| h.model.hi[k] * 1e3);
    println!(
        "housing inside {:.1} x {:.1} x {:.1} mm",
        mm[0], mm[1], mm[2]
    );
    let write = |p: &str, text: String| {
        std::fs::write(p, text).map_err(|e| format!("{p}: {e}"))?;
        println!("wrote {p}");
        Ok::<(), String>(())
    };
    if let Some(p) = html {
        write(
            p,
            trace_core::view3d::html(&h.model, "Three-band multiplexer"),
        )?;
    }
    if let Some(p) = hfss {
        let set = fem3d::Setup {
            f_adapt: 7.6,
            also: vec![3.8, 1.9],
            sweep: (0..397).map(|i| 0.1 + 0.025 * f64::from(i)).collect(),
            max_passes: 14,
            delta_s: 0.02,
            z_ref: Some(50.0),
            order: 2,
            ..Default::default()
        };
        let name = Path::new(p)
            .file_stem()
            .map_or("mux".into(), |n| n.to_string_lossy());
        let opt = trace_core::hfss::Options {
            run: true,
            copper: THICK,
            thick: true,
            name: name.into(),
            ..Default::default()
        };
        let e = trace_core::hfss::script_with(&h.model, &set, "Three-band multiplexer", &opt);
        for n in &e.notes {
            println!("  note: {n}");
        }
        write(p, e.script)?;
    }
    if let Some(p) = csv {
        let mut t = String::from("GHz,S11 dB,S11 deg");
        for k in 1..=m.bands.len() {
            t += &format!(",S{0}1 dB,S{0}1 deg", k + 1);
        }
        t += "\n";
        for i in 0..397 {
            let f = 0.1 + 0.025 * f64::from(i);
            // (Each part as it was solved last; the lengths tuned since by
            // calculation.)
            let out = if seen.is_empty() {
                m.s(f, true)
            } else {
                m.by_parts(seen, f)
            };
            let (s, v) = m.with_leads(&h.leads, f, out);
            t += &format!("{f:.3}");
            for v in std::iter::once(s).chain(v) {
                let deg = v.im.atan2(v.re).to_degrees();
                t += &format!(",{:.3},{deg:.2}", 20.0 * v.norm().max(1e-9).log10());
            }
            t += "\n";
        }
        write(p, t)?;
    }
    Ok(())
}

pub fn run(rest: &[&str]) -> Result<(), String> {
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for r in rest {
        let (k, v) = r.split_once('=').ok_or(format!("{r}: key=value\n{HELP}"))?;
        kv.insert(k, v);
    }
    let dir = Path::new(kv.remove("dir").ok_or(HELP)?).to_path_buf();
    let files = ["html", "hfss", "csv"].map(|k| kv.remove(k));
    let mut whole = |k: &str, d: usize| -> Result<usize, String> {
        kv.remove(k).map_or(Ok(d), |v| {
            v.parse().map_err(|_| format!("{k}={v}: a number"))
        })
    };
    let (rounds, n) = (whole("rounds", 2)?, whole("solve", 60_000)?);
    if let Some(k) = kv.keys().next() {
        return Err(format!("{k}: not known\n{HELP}"));
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let want = |lo, hi, shut: &[[f64; 2]], lose| Want {
        lo,
        hi,
        shut: shut.to_vec(),
        by: 55.0,
        lose,
    };
    let bands = vec![
        want(0.0, 1.9, &[[2.3, 7.6]], 1.7),
        want(2.1, 3.8, &[[0.0, 1.6], [4.6, 8.0]], 1.7),
        want(4.2, 7.6, &[[0.0, 3.2], [9.2, 15.0]], 1.3),
    ];
    let step = |low_to, high_from, orders, a, low_wide, strip| Step {
        strip,
        low_to,
        high_from,
        orders,
        channel: Channel {
            a,
            b: 3.0,
            d: 0.127,
            er: 2.2,
            tand: 9e-4,
            rough: 0.0,
        },
        low_wide,
        thin: 0.15,
    };
    let steps = [
        step(7.85, None, [11, 0], 9.0, 6.5, 0.0),
        step(3.95, Some(4.05), [15, 13], 9.0, 7.5, 1.4),
        step(1.97, Some(2.03), [17, 13], 12.0, 11.0, 0.0),
    ];
    let mut m = Metal::start(bands, &steps, 50.0)?;

    // The junctions by themselves.
    for k in 0..steps.len() {
        let Some(model) = m.junction(k) else { continue };
        let model = model.thick(THICK);
        let file = dir.join(format!("junction{k}.txt"));
        if rows(&file).is_none() {
            let set = fem3d::Setup {
                f_adapt: 8.0,
                also: vec![3.0],
                sweep: (0..31).map(|i| 0.1 + 0.5 * f64::from(i)).collect(),
                start: model.layered(8.0, 20_000),
                max_passes: 8,
                delta_s: 0.005,
                max_unknowns: 160_000,
                z_ref: Some(50.0),
                order: 2,
                ..Default::default()
            };
            let r = fem3d::solve(&model, &set, |_| true)?;
            save(&file, &table(&r.f, &r.s))?;
            eprintln!("junction {k} solved");
        }
        let (f, s) = untable(&rows(&file).ok_or("a junction's file cannot be read")?);
        m.tees[k] = Some(Tee { f, s });
    }

    let tops = [9.2, 5.0, 9.2, 2.8, 5.0];
    let from = [0.3, 0.3, 3.0, 0.3, 1.5];
    let mut joined: Vec<Seen> = Vec::new();
    for r in 0..=rounds {
        let file = dir.join(format!("tuned{r}.txt"));
        match rows(&file).as_deref() {
            Some([sizes, add, more @ ..]) if sizes.len() == m.dials() && add.len() == m.dials() => {
                m = m.sized(sizes);
                m.add.clone_from(add);
                if let Some(learnt) = more.first() {
                    m.recall(learnt);
                }
            }
            _ => {
                if r == 0 {
                    // First with points for junctions, which come in by steps.
                    let tees = m.tees.clone();
                    m.tees = vec![None; steps.len()];
                    m.tune(2, 28);
                    m.tune(8, 50);
                    for q in [0.5, 1.0] {
                        m.tees = (tees.iter())
                            .map(|t| t.as_ref().map(|t| part(t, q)))
                            .collect();
                        m.tune(8, 50);
                    }
                    m.tees = tees;
                }
                let left = m.tune(8, 50);
                eprintln!("round {r}: tuned, {left:.3} left");
                let all = [m.sizes(), m.add.clone(), m.learnt()];
                save(&file, &all.map(line).concat())?;
            }
        }
        say(&format!("round {r}, calculated:"), &m.worst(true));
        if r == rounds {
            give(&m, files, &joined)?;
            break;
        }
        let drawn = m.drawn();
        let mut seen: Vec<Seen> = Vec::new();
        for (i, (p, _)) in drawn.sections().into_iter().enumerate() {
            let file = dir.join(format!("seen{r}_{i}.txt"));
            if rows(&file).is_none() {
                let (a, b) = (from[i], tops[i]);
                let model = p.model().thick(THICK);
                let at = std::time::Instant::now();
                let set = fem3d::Setup {
                    f_adapt: b,
                    sweep: (0..22).map(|j| a + (b - a) * f64::from(j) / 21.0).collect(),
                    start: model.layered(b, n),
                    max_passes: 1,
                    max_unknowns: 450_000,
                    z_ref: Some(50.0),
                    order: 2,
                    ..Default::default()
                };
                let s = fem3d::solve(&model, &set, |_| true)?;
                save(&file, &table(&s.f, &s.s))?;
                let (u, t) = (s.passes[0].unknowns, at.elapsed().as_secs());
                eprintln!("round {r}: filter {i} solved, {u} unknowns, {t} s");
            }
            let (f, s) = untable(&rows(&file).ok_or("a filter's file cannot be read")?);
            seen.push((f, s.iter().map(|s| [s[0], s[2], s[3]]).collect()));
        }
        let left = m.learn(&seen);
        println!("  each filter's S learnt to within {left:.3?}");
        say(
            &format!("round {r}, joined from its parts in 3D:"),
            &m.worst_of(|f| m.by_parts(&seen, f)),
        );
        joined = seen;
    }
    Ok(())
}
