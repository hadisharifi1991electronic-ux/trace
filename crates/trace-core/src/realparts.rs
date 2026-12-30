//! Real parts: a maker's series of coils, capacitors or resistors, from its
//! folder of S-parameter files, one a value.

use crate::filter_sss::to_z;
use crate::reflectless::What;
use faer::c64;
use std::f64::consts::PI;
use std::path::Path;

/// One value of a series: its impedance from end to end.
#[derive(Clone, Debug)]
pub struct Real {
    /// The file's name, without its ending.
    pub name: String,
    pub what: What,
    /// As marked: ohm, nH, pF.
    pub value: f64,
    /// The maker's fixture, already taken off, where it is known.
    pub mount: Option<Mount>,
    f: Vec<f64>,
    z: Vec<c64>,
}

/// How a maker measured a series: between two planes on a line, whose
/// length the copper of a board solved in 3D counts already.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mount {
    /// What a file of it has in its name or in its remarks.
    mark: &'static str,
    /// Permittivity and thickness, mm, of its board; its line's width.
    er: f64,
    h: f64,
    wide: f64,
    /// Between the planes, mm.
    span: f64,
    /// Loss by the data sheet, ohm at 1 GHz: as `Kit::esr`.
    esr: f64,
    /// The part's length, width and height, and how far its ends' metal
    /// reaches in, mm.
    body: [f64; 4],
    /// Permittivity to show it by.
    look: f64,
}

/// The series known so far, from their data sheets.
const MOUNTS: [Mount; 3] = [
    // Planes at the capacitor's ends, 13.3 mil RO4350, 29 mil lines.
    Mount {
        mark: "600S",
        er: 3.66,
        h: 0.338,
        wide: 0.737,
        span: 1.6,
        esr: 0.08,
        body: [1.6, 0.81, 0.85, 0.36],
        look: 40.0,
    },
    // Planes at the pads' edges, 26 mil apart in air over brass, lines on
    // 25 mil alumina.
    Mount {
        mark: "06HP",
        er: 1.0,
        h: 0.635,
        wide: 0.762,
        span: 0.66,
        esr: 0.0,
        body: [1.75, 1.09, 0.94, 0.33],
        look: 9.0,
    },
    // Planes at the pads, on quartz.
    Mount {
        mark: "FC-0603",
        er: 3.8,
        h: 0.5,
        wide: 0.9,
        span: 0.7,
        esr: 0.0,
        body: [1.626, 0.813, 0.381, 0.38],
        look: 9.8,
    },
];

impl Mount {
    /// Its line's impedance and effective permittivity.
    fn line(&self) -> (f64, f64) {
        let sub = crate::filter_line::Sub {
            strip: false,
            er: self.er,
            tand: 0.0,
            h: self.h,
            t: 0.0,
            rough: 0.0,
            sigma: crate::filter_line::COPPER,
        };
        sub.line(self.wide).map_or((50.0, 1.0), |l| (l.z0, l.eeff))
    }

    /// The part alone, of what was measured between the planes at `f` GHz.
    fn off(&self, (zl, e): (f64, f64), s: [c64; 3], z0: f64, f: f64) -> c64 {
        let c = c64::new;
        let t = PI * f * 1e9 * e.sqrt() / 299_792_458.0 * self.span * 1e-3;
        // Half the span taken off each side.
        let (i, one) = (c(0.0, 1.0), c(1.0, 0.0));
        let (k, x) = (c(t.cos(), 0.0), i * c(-zl * t.sin(), 0.0));
        let d = c(2.0, 0.0) * s[1];
        let a = ((one + s[0]) * (one - s[2]) + s[1] * s[1]) / d;
        let b = to_z(s, z0);
        let m = ((one - s[0]) * (one - s[2]) - s[1] * s[1]) / d / c(z0, 0.0);
        let q = ((one - s[0]) * (one + s[2]) + s[1] * s[1]) / d;
        (k * a + x * m) * x + (k * b + x * q) * k
    }
}

/// What there is to choose from.
#[derive(Clone, Debug, Default)]
pub struct Kit {
    pub parts: Vec<Real>,
    /// The capacitors' series resistance at 1 GHz, growing as the root of
    /// frequency, where it is known better than from a file: a good one's
    /// loss is less than a network analyser tells. 0: the files'.
    pub esr: f64,
}

/// A capacitor's own inductance, H, and one over its capacitance, 1/F: from
/// its first point and one higher up.
fn lc(f: &[f64], z: &[c64]) -> (f64, f64) {
    let j = f.partition_point(|x| *x < 3.0 * f[0]).min(f.len() - 1);
    let (wa, wb) = (2e9 * PI * f[0], 2e9 * PI * f[j]);
    let l = (z[j].im * wb - z[0].im * wa) / (wb * wb - wa * wa);
    (l, wa * (wa * l - z[0].im))
}

/// The values a name may stand for: 8N2, 10N, R10, 2R4, 101, 50 Ohm, 1K.
fn marks(name: &str, what: What) -> Vec<f64> {
    let b: Vec<char> = name.to_uppercase().chars().collect();
    let num = |s: &[char]| s.iter().collect::<String>().parse::<f64>().ok();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut v = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let n = digits(i);
        let after = b.get(i + n).copied();
        // 8N2, 2R4; 10N; R10 (of a coil: 0.10 uH).
        let point = |c: char| c == 'R' || (c == 'N' && what == What::L);
        if let Some(c) = after.filter(|c| point(*c)) {
            let m = digits(i + n + 1);
            if n > 0 {
                // (One figure or two may follow, then a tolerance or a size.)
                let a = num(&b[i..i + n]).unwrap_or(0.0);
                for part in m.min(1)..=m.min(2) {
                    let q = num(&b[i + n + 1..i + n + 1 + part]).unwrap_or(0.0);
                    v.push(a + q / 10f64.powi(part as i32));
                }
            }
            if n == 0 && c == 'R' && m > 0 {
                let k = if what == What::L { 1e3 } else { 1.0 };
                let q = num(&b[i + 1..i + 1 + m]).unwrap_or(0.0);
                v.push(k * q / 10f64.powi(m as i32));
            }
        }
        // 101: two figures and the zeros after them.
        for j in 0..(n + 1).saturating_sub(3) {
            if let (Some(a), Some(z)) = (num(&b[i + j..i + j + 2]), num(&b[i + j + 2..i + j + 3])) {
                v.push(a * 10f64.powf(z));
            }
        }
        if n > 0 && what == What::R {
            let a = num(&b[i..i + n]).unwrap_or(0.0);
            v.push(if after == Some('K') { 1e3 * a } else { a });
        }
        i += n.max(1);
    }
    v
}

impl Real {
    /// From a Touchstone file's text; what sort it is shows in the numbers.
    pub fn parse(name: &str, text: &str) -> Result<Real, String> {
        let n = crate::touchstone::parse(text, 2)?;
        let c = |v: &crate::fdtd::Cx| c64::new(v.re, v.im);
        // (A point at 0 GHz is made up.)
        let (f, z): (Vec<f64>, Vec<c64>) = (n.f.iter().zip(&n.s))
            .filter(|(f, _)| **f > 0.0)
            .map(|(f, s)| (*f, to_z([c(&s[0]), c(&s[2]), c(&s[3])], n.z_ref)))
            .unzip();
        if f.len() < 2 || z.iter().any(|z| !(z.re.is_finite() && z.im.is_finite())) {
            return Err("no part in line between its two ports".into());
        }
        let w = 2.0 * PI * f[0] * 1e9;
        let (what, about) = if z[0].re > 5.0 * z[0].im.abs() && z[0].re > 1.0 {
            (What::R, z[0].re)
        } else if z[0].im > 0.0 {
            (What::L, z[0].im / w * 1e9)
        } else {
            (What::C, 1e12 / lc(&f, &z).1)
        };
        let far = |v: &f64| (v.max(1e-9) / about).ln().abs();
        let value = marks(name, what)
            .into_iter()
            .min_by(|a, b| far(a).total_cmp(&far(b)))
            .filter(|v| far(v) < 0.35)
            .ok_or(format!("its {about:.3} is not what its name says"))?;
        let known =
            |m: &&Mount| name.contains(m.mark) || n.comments.iter().any(|c| c.contains(m.mark));
        let mount = MOUNTS.iter().find(known).copied();
        let z = mount.map_or(z, |m| {
            let line = m.line();
            let rows = n.f.iter().zip(&n.s).filter(|(f, _)| **f > 0.0);
            rows.map(|(f, s)| m.off(line, [c(&s[0]), c(&s[2]), c(&s[3])], n.z_ref, *f))
                .collect()
        });
        Ok(Real {
            mount,
            name: name.into(),
            what,
            value,
            f,
            z,
        })
    }

    /// Its impedance at `f` GHz.
    pub fn z(&self, f: f64) -> c64 {
        let (n, w) = (self.f.len(), 2.0 * PI * f * 1e9);
        let k = self.f.partition_point(|x| *x < f);
        if k == 0 {
            // Under the file: as what it is.
            let (f0, z) = (self.f[0], self.z[0]);
            return match self.what {
                What::R => z,
                What::L => c64::new(z.re * (f / f0).sqrt(), z.im * f / f0),
                What::C => {
                    let (l, d) = lc(&self.f, &self.z);
                    c64::new(z.re, w * l - d / w)
                }
            };
        }
        if k == n {
            return self.z[n - 1];
        }
        let t = (f - self.f[k - 1]) / (self.f[k] - self.f[k - 1]);
        self.z[k - 1] * c64::new(1.0 - t, 0.0) + self.z[k] * c64::new(t, 0.0)
    }
}

impl Kit {
    /// The body of a part, as `Mount::body`, and a permittivity to show it
    /// by; None where its series is not known.
    pub fn body(&self, what: What, v: f64) -> Option<([f64; 4], f64)> {
        self.near(what, v)?.mount.map(|m| (m.body, m.look))
    }

    /// Adds a folder's files; those of size `chip` alone where names tell.
    /// Says how many.
    pub fn add(&mut self, dir: &Path, chip: &str) -> Result<usize, String> {
        let mut files = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d)
                .map_err(|e| format!("{}: {e}", d.display()))?
                .flatten()
            {
                let p = e.path();
                if p.is_dir() {
                    todo.push(p);
                } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("s2p")) {
                    files.push(p);
                }
            }
        }
        files.sort();
        let name = |p: &Path| {
            p.file_stem()
                .map_or(String::new(), |s| s.to_string_lossy().into_owned())
        };
        if files.iter().any(|p| name(p).contains(chip)) {
            files.retain(|p| name(p).contains(chip));
        }
        let mut n = 0;
        for p in &files {
            let text = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
            let r = Real::parse(&name(p), &String::from_utf8_lossy(&text))
                .map_err(|e| format!("{}: {e}", p.display()))?;
            let same = |q: &Real| q.what == r.what && q.value == r.value;
            if !self.parts.iter().any(same) {
                self.parts.push(r);
                n += 1;
            }
        }
        if n == 0 {
            return Err(format!("{}: no .s2p files of parts", dir.display()));
        }
        Ok(n)
    }

    /// The nearest there is.
    pub fn near(&self, what: What, v: f64) -> Option<&Real> {
        let far = |r: &&Real| (r.value / v).ln().abs();
        (self.parts.iter().filter(|r| r.what == what)).min_by(|a, b| far(a).total_cmp(&far(b)))
    }

    /// Impedance of a part of value `v`; of one between two there are, as
    /// the nearest scaled.
    pub fn z(&self, what: What, v: f64, f: f64) -> Option<c64> {
        let r = self.near(what, v)?;
        let k = match what {
            What::C => r.value / v,
            _ => v / r.value,
        };
        let mut z = r.z(f) * c64::new(k, 0.0);
        let sheet = r.mount.map_or(0.0, |m| m.esr);
        let esr = if self.esr > 0.0 { self.esr } else { sheet };
        if what == What::C && esr > 0.0 {
            z.re = esr * f.sqrt();
        }
        z.re = z.re.max(0.0);
        Some(z)
    }

    /// Resistor, coil and capacitor (ohm, nH, pF) that stand for a part at
    /// `f` GHz and at twice that: a coil's three across each other, a
    /// capacitor's in a row.
    pub fn rlc(&self, what: What, v: f64, f: f64) -> Option<[f64; 3]> {
        let (a, b) = (self.z(what, v, f)?, self.z(what, v, 2.0 * f)?);
        let (w, u) = (2e9 * PI * f, 4e9 * PI * f);
        // x = p w - q / w at both.
        let two = |x: f64, y: f64| {
            let p = (y * u - x * w) / (u * u - w * w);
            (p, w * (p * w - x))
        };
        Some(match what {
            What::R => [a.re, 0.0, 0.0],
            What::L => {
                let y = |z: c64| c64::new(1.0, 0.0) / z;
                let (cp, l) = two(y(a).im, y(b).im);
                [1.0 / y(a).re, 1e9 / l, (cp * 1e12).max(0.0)]
            }
            What::C => {
                let (l, d) = two(a.im, b.im);
                [a.re, (l * 1e9).max(0.0), 1e12 / d]
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A part in line, as a maker's file has it.
    fn file(z: impl Fn(f64) -> c64, from: f64) -> String {
        let mut o = String::from("! a part\n# GHz S RI R 50\n0 1 0 0 0 0 0 1 0\n");
        for i in 0..200 {
            let f = from + 0.05 * f64::from(i);
            let z = z(2e9 * PI * f) / c64::new(50.0, 0.0);
            let d = z + c64::new(2.0, 0.0);
            let (r, t) = (z / d, c64::new(2.0, 0.0) / d);
            o += &format!(
                "{f} {} {} {} {} {} {} {} {}\n",
                r.re, r.im, t.re, t.im, t.re, t.im, r.re, r.im
            );
        }
        o
    }

    #[test]
    fn names_and_numbers_agree() {
        let coil = |l: f64| move |w: f64| c64::new(0.4, w * l * 1e-9);
        let cap = |p: f64| move |w: f64| c64::new(0.1, w * 0.4e-9 - 1e12 / (w * p));
        let ohm = |r: f64| move |_: f64| c64::new(r, 0.0);
        for (n, v) in [
            ("06HP8N2", 8.2),
            ("06HP5N1", 5.1),
            ("06HP10N", 10.0),
            ("06HPR10", 100.0),
        ] {
            let r = Real::parse(n, &file(coil(v * 0.97), 0.05)).unwrap();
            assert_eq!((r.what, r.value), (What::L, v), "{n}");
        }
        for (n, v) in [
            ("600S2R4", 2.4),
            ("600S100", 10.0),
            ("600S0R5", 0.5),
            ("GJM1555C1H2R2BB01", 2.2),
        ] {
            let r = Real::parse(n, &file(cap(v * 1.02), 0.4)).unwrap();
            assert_eq!((r.what, r.value), (What::C, v), "{n}");
            // Under where the file starts, and between; of a known series
            // the fixture is off.
            for f in [0.1, 0.725].into_iter().filter(|_| r.mount.is_none()) {
                let want = cap(v * 1.02)(2e9 * PI * f).im;
                assert!((r.z(f).im / want - 1.0).abs() < 0.01, "{n} {f}");
            }
        }
        for (n, v) in [("FC-0603-Flip Chip - 50 Ohm", 50.0), ("FC0402-1K Ohm", 1e3)] {
            let r = Real::parse(n, &file(ohm(v), 0.1)).unwrap();
            assert_eq!((r.what, r.value), (What::R, v), "{n}");
        }
        assert!(Real::parse("600S2R4", &file(cap(9.0), 0.4)).is_err());
        let kit = Kit {
            parts: vec![Real::parse("GJM2R4", &file(cap(2.4), 0.4)).unwrap()],
            esr: 0.08,
        };
        let [r, l, c] = kit.rlc(What::C, 2.4, 1.0).unwrap();
        assert!((r - 0.08).abs() < 1e-6 && (l - 0.4).abs() < 0.01 && (c - 2.4).abs() < 0.01);
    }

    /// The fixture itself in 3D: what is left of a part measured in it
    /// must be the part.
    #[test]
    #[ignore = "a minute of 3D"]
    fn off_the_fixture() {
        use crate::antenna::{dbox, sheet};
        use crate::fem3d::{terminate, Copper, Lumped, Model, Setup, Wall};
        let m = MOUNTS[0];
        let (mm, w, g, far) = (1e-3, m.wide / 2.0, 0.35, 6.0);
        let at = |a: f64, b: f64| [[a, -w], [b, -w], [b, w], [a, w]];
        let port = |name: &str, axis, z: f64, lo: [f64; 2], hi: [f64; 2], dir| Lumped {
            name: name.into(),
            axis,
            z: z * mm,
            lo: lo.map(|v| v * mm),
            hi: hi.map(|v| v * mm),
            dir,
            r: 50.0,
            film: false,
        };
        let side = Wall::Radiation;
        let model = Model {
            spec_ghz: None,
            lo: [-8.0 * mm, -4.0 * mm, 0.0],
            hi: [8.0 * mm, 4.0 * mm, 5.0 * mm],
            walls: [side, side, side, side, Wall::Pec, side],
            er: 1.0,
            solids: vec![dbox([-far, -4.0, 0.0], [far, 4.0, m.h], m.er, 0.0037)],
            sheets: vec![
                sheet(
                    0.0,
                    &[[-far, -4.0], [far, -4.0], [far, 4.0], [-far, 4.0]],
                    0,
                ),
                sheet(m.h, &at(-far, -g), 1),
                sheet(m.h, &at(g, far), 2),
            ],
            ports: Vec::new(),
            copper: Some(Copper {
                rough_um: 0.0,
                sigma: crate::filter_line::COPPER,
                walls: [false, false, false, false, true, false],
            }),
            lumped: vec![
                port("P1", 0, -far, [-w, 0.0], [w, m.h], 1),
                port("P2", 0, far, [-w, 0.0], [w, m.h], 1),
                port("X", 2, m.h, [-g, -w], [g, w], 0),
            ],
        };
        let set = Setup {
            f_adapt: 3.0,
            sweep: vec![1.0, 2.0, 3.0],
            max_unknowns: 150_000,
            max_passes: 8,
            z_ref: Some(50.0),
            order: 2,
            delta_s: 0.005,
            ..Default::default()
        };
        let sol = crate::fem3d::solve(&model, &set, |_| true).unwrap();
        // The whole line between the ports is the fixture's span here.
        let whole = Mount {
            span: 2.0 * far,
            ..m
        };
        let line = whole.line();
        for (f, s) in sol.f.iter().zip(&sol.s) {
            let w = 2e9 * PI * f;
            // What the ports at the line's ends add, by nothing in the gap.
            let mut ends = c64::new(0.0, 0.0);
            for (n, z) in [
                ("0", c64::new(0.0, 0.0)),
                ("2.4 pF", c64::new(0.08, -1.0 / (w * 2.4e-12))),
                ("9 nH", c64::new(0.6, w * 9e-9)),
                ("50 ohm", c64::new(50.0, 0.0)),
                ("open", c64::new(1e9, 0.0)),
            ] {
                let r = c64::new(50.0, 0.0);
                let t = terminate(s, 3, &[(2, (z - r) / (z + r))]);
                let got = whole.off(line, [t[0], t[2], t[3]], 50.0, *f) - ends;
                println!(
                    "{f} GHz {n}: {:.3} {:+.3}j, back {:.3} {:+.3}j",
                    z.re, z.im, got.re, got.im
                );
                if n == "0" {
                    ends = got;
                } else if n != "open" {
                    assert!((got - z).norm_sqr() < 4e-4 * z.norm_sqr());
                }
            }
        }
    }
}
