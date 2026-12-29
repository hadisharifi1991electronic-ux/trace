//! What a transistor does when driven hard: its currents and charges in
//! time, everything round it at each harmonic, both made to agree (harmonic
//! balance). From that the load it wants for power or efficiency, what it
//! then looks like from the source, and how it is driven into compression.
//!
//! The device is a bipolar one after Gummel and Poon, as makers give it: a
//! `.lib` or an ADS `.net` with the package round it.

use crate::reflectless::wave;
pub use faer::c64;
use std::collections::HashMap;
use std::f64::consts::PI;

/// As SPICE names them; volts, amperes, farads, seconds, ohm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bjt {
    pub is: f64,
    pub bf: f64,
    pub nf: f64,
    pub vaf: f64,
    pub ikf: f64,
    pub ise: f64,
    pub ne: f64,
    pub br: f64,
    pub nr: f64,
    pub var: f64,
    pub ikr: f64,
    pub isc: f64,
    pub nc: f64,
    pub rb: f64,
    pub irb: f64,
    pub rbm: f64,
    pub re: f64,
    pub rc: f64,
    pub cje: f64,
    pub vje: f64,
    pub mje: f64,
    pub tf: f64,
    pub xtf: f64,
    pub vtf: f64,
    pub itf: f64,
    pub cjc: f64,
    pub vjc: f64,
    pub mjc: f64,
    pub xcjc: f64,
    pub tr: f64,
    pub cjs: f64,
    pub vjs: f64,
    pub mjs: f64,
    pub fc: f64,
}

/// A coil, capacitor or resistor of the package.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// 'R', 'L' or 'C'.
    pub kind: char,
    pub name: String,
    pub at: [String; 2],
    /// Ohm, H, F.
    pub v: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    /// Collector, base, then all that is emitter.
    pub pins: Vec<String>,
    pub parts: Vec<Part>,
    /// The bare transistor's collector, base and emitter.
    pub q: [String; 3],
    pub bjt: Bjt,
}

/// Also `1.4e-015`, as some files have it.
fn number(t: &str) -> Option<f64> {
    (t.parse().ok()).or_else(|| crate::spice::number(t))
}

/// `C=0.05 pF`, as ADS has it, with the unit put into the number.
fn unitless(l: &str) -> String {
    let mut o: Vec<String> = Vec::new();
    for w in l.split_whitespace() {
        let scale = ["f", "p", "n", "u", "m", "", "k"].iter().position(|p| {
            ["F", "H", "Ohm", "sec", "V", "A"]
                .iter()
                .any(|u| w.strip_prefix(p) == Some(u))
        });
        let last = o.last().and_then(|l| l.rsplit_once('='));
        let value = last.and_then(|(n, v)| Some((n, v.parse::<f64>().ok()?)));
        if let (Some(k), Some((n, v))) = (scale, value) {
            let all = format!("{n}={:e}", v * 10f64.powi(3 * k as i32 - 15));
            o.pop();
            o.push(all);
            continue;
        }
        o.push(w.into());
    }
    o.join(" ")
}

/// Lines with their continuations joined, comments gone.
fn lines(t: &str) -> Vec<String> {
    let mut o: Vec<String> = Vec::new();
    let mut on = false;
    for l in t.lines() {
        let l = l.split(';').next().unwrap_or("").trim();
        if l.is_empty() || l.starts_with('*') {
            on = false;
            continue;
        }
        let (l, more) = match l.strip_suffix('\\') {
            Some(l) => (l.trim(), true),
            None => (l, false),
        };
        let plus = l.strip_prefix('+');
        match (plus, o.last_mut()) {
            (Some(l), Some(p)) => *p += &format!(" {}", l.trim()),
            (None, Some(p)) if on => *p += &format!(" {l}"),
            _ => o.push(l.to_string()),
        }
        on = more;
    }
    o
}

/// `a = 1  b=2` as pairs, names in small letters.
fn values(t: &str) -> HashMap<String, f64> {
    let t = t.replace(['(', ')', ','], " ").replace('=', " = ");
    let w: Vec<&str> = t.split_whitespace().collect();
    (w.windows(3))
        .filter(|w| w[1] == "=")
        .filter_map(|w| Some((w[0].to_ascii_lowercase(), number(w[2])?)))
        .collect()
}

impl Bjt {
    fn new(p: &HashMap<String, f64>) -> Result<Bjt, String> {
        let get = |k: &str, d: f64| p.get(k).copied().unwrap_or(d);
        // (0 stands for "none" where a division follows.)
        let huge = |k: &str| match get(k, 0.0) {
            0.0 => f64::INFINITY,
            v => v,
        };
        let is = get("is", 1e-16);
        let rb = get("rb", 0.0);
        let q = Bjt {
            is,
            bf: get("bf", 100.0),
            nf: get("nf", 1.0),
            vaf: huge("vaf"),
            ikf: huge("ikf"),
            ise: get("ise", 0.0),
            ne: get("ne", 1.5),
            br: get("br", 1.0),
            nr: get("nr", 1.0),
            var: huge("var"),
            ikr: huge("ikr"),
            isc: get("isc", 0.0),
            nc: get("nc", 2.0),
            rb,
            irb: get("irb", 0.0),
            rbm: match get("rbm", 0.0) {
                0.0 => rb,
                v => v,
            },
            re: get("re", 0.0),
            rc: get("rc", 0.0),
            cje: get("cje", 0.0),
            vje: get("vje", 0.75),
            mje: get("mje", 0.33),
            tf: get("tf", 0.0),
            xtf: get("xtf", 0.0),
            vtf: huge("vtf"),
            itf: get("itf", 0.0),
            cjc: get("cjc", 0.0),
            vjc: get("vjc", 0.75),
            mjc: get("mjc", 0.33),
            xcjc: get("xcjc", 1.0),
            tr: get("tr", 0.0),
            cjs: get("cjs", 0.0),
            vjs: get("vjs", 0.75),
            mjs: get("mjs", 0.0),
            fc: get("fc", 0.5),
        };
        let fine = q.is > 0.0 && q.bf > 0.0 && q.br > 0.0 && q.nf > 0.0 && q.nr > 0.0;
        if fine && q.vje > 0.0 && q.vjc > 0.0 && (0.0..1.0).contains(&q.fc) {
            Ok(q)
        } else {
            Err("The transistor's model holds values that cannot be.".into())
        }
    }
}

impl Bjt {
    /// Names and values as SPICE has them, those that do nothing left out.
    pub fn told(&self) -> Vec<(&'static str, f64)> {
        let q = self;
        [
            ("Is", q.is),
            ("Bf", q.bf),
            ("Nf", q.nf),
            ("Vaf", q.vaf),
            ("Ikf", q.ikf),
            ("Ise", q.ise),
            ("Ne", q.ne),
            ("Br", q.br),
            ("Nr", q.nr),
            ("Var", q.var),
            ("Ikr", q.ikr),
            ("Isc", q.isc),
            ("Nc", q.nc),
            ("Rb", q.rb),
            ("Irb", q.irb),
            ("Rbm", q.rbm),
            ("Re", q.re),
            ("Rc", q.rc),
            ("Cje", q.cje),
            ("Vje", q.vje),
            ("Mje", q.mje),
            ("Tf", q.tf),
            ("Xtf", q.xtf),
            ("Vtf", q.vtf),
            ("Itf", q.itf),
            ("Cjc", q.cjc),
            ("Vjc", q.vjc),
            ("Mjc", q.mjc),
            ("Xcjc", q.xcjc),
            ("Tr", q.tr),
            ("Cjs", q.cjs),
            ("Vjs", q.vjs),
            ("Mjs", q.mjs),
            ("Fc", q.fc),
        ]
        .into_iter()
        .filter(|v| v.1.is_finite())
        .collect()
    }
}

impl Device {
    /// From a SPICE library or an ADS netlist: the part called `name`, or
    /// the only one there.
    pub fn new(text: &str, name: Option<&str>) -> Result<Device, String> {
        let all = lines(text);
        let same = |a: &str| name.is_none_or(|n| a.eq_ignore_ascii_case(n));
        let mut subs: Vec<(String, Vec<String>, Vec<Vec<String>>)> = Vec::new();
        let mut models: HashMap<String, (String, String)> = HashMap::new();
        let mut within = false;
        for l in &all {
            let l = &unitless(l);
            let spaced = l.replace(['(', ')'], " ");
            let w: Vec<String> = spaced.split_whitespace().map(String::from).collect();
            let Some(first) = w.first().map(|v| v.to_ascii_lowercase()) else {
                continue;
            };
            match first.as_str() {
                "define" | ".subckt" if w.len() >= 5 => {
                    let pins = w[2..].iter().take_while(|p| !p.contains('='));
                    subs.push((w[1].clone(), pins.cloned().collect(), Vec::new()));
                    within = true;
                }
                "end" | ".ends" => within = false,
                "model" | ".model" if w.len() > 3 => {
                    let rest = l.splitn(3, char::is_whitespace).nth(2).unwrap_or("");
                    // (`.MODEL Q NPN(` has its kind stuck to a bracket.)
                    models.insert(w[1].to_ascii_lowercase(), (w[2].clone(), rest.into()));
                }
                _ if within => {
                    if let Some(s) = subs.last_mut() {
                        s.2.push(w);
                    }
                }
                _ => {}
            }
        }
        let bipolar = |m: &(String, String)| -> Result<Bjt, String> {
            let kind = m.0.to_ascii_uppercase();
            let v = values(&m.1);
            if kind == "PNP" || v.get("pnp").is_some_and(|p| *p == 1.0) {
                return Err("Only NPN transistors yet.".into());
            }
            if kind != "NPN" && kind != "BJT" {
                return Err(format!(
                    "A model of kind {}: only bipolar ones after Gummel and Poon.",
                    m.0
                ));
            }
            Bjt::new(&v)
        };
        let found: Vec<_> = subs.iter().filter(|s| same(&s.0)).collect();
        if found.len() > 1 {
            let n: Vec<&str> = found.iter().map(|s| s.0.as_str()).collect();
            return Err(format!("Which one? {}", n.join(", ")));
        }
        let Some((title, pins, rows)) = found.first() else {
            // A bare model.
            let mut m = models.iter().filter(|m| same(m.0));
            let (Some((n, m)), None) = (m.next(), m.next()) else {
                return Err("No transistor of that name in the file.".into());
            };
            let pins = ["c", "b", "e"].map(String::from);
            return Ok(Device {
                name: n.to_uppercase(),
                pins: pins.to_vec(),
                parts: Vec::new(),
                q: pins,
                bjt: bipolar(m)?,
            });
        };
        let mut d: Option<Device> = None;
        let mut parts = Vec::new();
        for w in rows {
            if w.len() < 4 {
                continue;
            }
            let low = w[0].to_ascii_lowercase();
            // ADS: kind:name or model:name; SPICE: the name's first letter.
            let (kind, label) = match low.split_once(':') {
                Some((k, n)) => (k.to_string(), n.to_string()),
                None => (low[..1].to_string(), low.clone()),
            };
            let model = if models.contains_key(&kind) {
                Some(&kind)
            } else if kind == "q" {
                w[4..]
                    .iter()
                    .map(|m| m.to_ascii_lowercase())
                    .find(|m| models.contains_key(m))
                    .as_ref()
                    .and_then(|m| models.get_key_value(m))
                    .map(|m| m.0)
            } else {
                None
            };
            if let Some(m) = model {
                if d.is_some() {
                    return Err(format!("{title}: more than one transistor in it."));
                }
                d = Some(Device {
                    name: title.clone(),
                    pins: pins.clone(),
                    parts: Vec::new(),
                    q: [w[1].clone(), w[2].clone(), w[3].clone()],
                    bjt: bipolar(&models[m])?,
                });
                continue;
            }
            let Some(k) =
                Some(kind.to_ascii_uppercase()).filter(|k| ["R", "L", "C"].contains(&k.as_str()))
            else {
                return Err(format!("{title}: {} is not understood.", w.join(" ")));
            };
            let v = w[3..].iter().find_map(|v| number(v.rsplit('=').next()?));
            parts.push(Part {
                kind: k.chars().next().unwrap_or('R'),
                name: label,
                at: [w[1].clone(), w[2].clone()],
                v: v.ok_or(format!("{title}: {} has no value.", w[0]))?,
            });
        }
        let mut d = d.ok_or(format!("{title}: no transistor in it."))?;
        d.parts = parts;
        Ok(d)
    }

    pub fn read(p: &std::path::Path, name: Option<&str>) -> Result<Device, String> {
        let b = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        Device::new(&String::from_utf8_lossy(&b), name)
    }
}

/// kT/q at 25 °C, where such models are made.
const VT: f64 = 1.380649e-23 * 298.15 / 1.602176634e-19;

/// A value and how it changes with the four places' voltages.
#[derive(Clone, Copy)]
struct D([f64; 5]);

impl D {
    fn k(v: f64) -> D {
        D([v, 0.0, 0.0, 0.0, 0.0])
    }
    fn on(self, v: f64, slope: f64) -> D {
        let a = self.0;
        D([v, a[1] * slope, a[2] * slope, a[3] * slope, a[4] * slope])
    }
    fn v(self) -> f64 {
        self.0[0]
    }
}

impl std::ops::Add for D {
    type Output = D;
    fn add(self, b: D) -> D {
        D(std::array::from_fn(|i| self.0[i] + b.0[i]))
    }
}
impl std::ops::Sub for D {
    type Output = D;
    fn sub(self, b: D) -> D {
        D(std::array::from_fn(|i| self.0[i] - b.0[i]))
    }
}
impl std::ops::Mul for D {
    type Output = D;
    fn mul(self, b: D) -> D {
        let (x, y) = (self.0, b.0);
        D(std::array::from_fn(|i| {
            if i == 0 {
                x[0] * y[0]
            } else {
                x[i] * y[0] + x[0] * y[i]
            }
        }))
    }
}
impl std::ops::Div for D {
    type Output = D;
    fn div(self, b: D) -> D {
        let r = 1.0 / b.v();
        self * b.on(r, -r * r)
    }
}

/// `i (exp(v / n) - 1)`, straight on where it would run away.
fn diode(v: D, i: f64, n: f64) -> D {
    const TOP: f64 = 60.0;
    let x = v.v() / n;
    if i == 0.0 {
        return D::k(0.0);
    }
    if x > TOP {
        let e = TOP.exp();
        return v.on(i * (e * (1.0 + x - TOP) - 1.0), i * e / n);
    }
    let e = x.exp();
    v.on(i * (e - 1.0), i * e / n)
}

/// The charge of a junction.
fn depletion(v: D, c: f64, p: f64, m: f64, fc: f64) -> D {
    let x = v.v();
    if x < fc * p {
        let u = 1.0 - x / p;
        let s = u.powf(-m);
        return v.on(c * p * (1.0 - u * s) / (1.0 - m), c * s);
    }
    let f1 = p * (1.0 - (1.0 - fc).powf(1.0 - m)) / (1.0 - m);
    let f2 = (1.0 - fc).powf(1.0 + m);
    let f3 = 1.0 - fc * (1.0 + m);
    let q = c * (f1 + (f3 * (x - fc * p) + m / (2.0 * p) * (x * x - fc * fc * p * p)) / f2);
    v.on(q, c * (f3 + m * x / p) / f2)
}

impl Bjt {
    /// Currents into, and charges at, the base outside its resistance, the
    /// base, the collector and the emitter inside.
    fn at(&self, v: [f64; 4]) -> ([D; 4], [D; 4]) {
        let p: [D; 4] = std::array::from_fn(|i| {
            let mut d = D::k(v[i]);
            d.0[i + 1] = 1.0;
            d
        });
        let (vbe, vbc) = (p[1] - p[3], p[1] - p[2]);
        let one = D::k(1.0);
        let fwd = diode(vbe, self.is, self.nf * VT);
        let back = diode(vbc, self.is, self.nr * VT);
        let leak = [
            diode(vbe, self.ise, self.ne * VT),
            diode(vbc, self.isc, self.nc * VT),
        ];
        let q1 = one / (one - vbc * D::k(1.0 / self.vaf) - vbe * D::k(1.0 / self.var));
        let q2 = fwd * D::k(1.0 / self.ikf) + back * D::k(1.0 / self.ikr);
        let u = one + D::k(4.0) * q2;
        let root = u.v().max(1e-12).sqrt();
        let qb = q1 * (one + u.on(root, 0.5 / root)) * D::k(0.5);
        let ic = (fwd - back) / qb - back * D::k(1.0 / self.br) - leak[1];
        let ib = fwd * D::k(1.0 / self.bf) + leak[0] + back * D::k(1.0 / self.br) + leak[1];
        // The base's resistance falls as current fills it.
        let ohm = if self.irb > 0.0 {
            let r = (ib.v().max(0.0) / self.irb).max(1e-9);
            let k = 144.0 / (PI * PI);
            let z = ((1.0 + k * r).sqrt() - 1.0) / (24.0 / (PI * PI) * r.sqrt());
            let t = z.tan();
            D::k(self.rbm + 3.0 * (self.rb - self.rbm) * (t - z) / (z * t * t))
        } else {
            D::k(self.rbm) + D::k(self.rb - self.rbm) / qb
        };
        let into = if self.rb > 0.0 {
            (p[0] - p[1]) / ohm
        } else {
            (p[0] - p[1]) * D::k(1e3)
        };
        // Carriers on their way, more of them (and slower) at high current.
        let slow = if self.xtf > 0.0 && fwd.v() > 0.0 {
            let part = fwd / (fwd + D::k(self.itf));
            let e = (vbc.v() / (1.44 * self.vtf)).min(40.0).exp();
            one + D::k(self.xtf) * part * part * vbc.on(e, e / (1.44 * self.vtf))
        } else {
            one
        };
        let qbe =
            D::k(self.tf) * slow * fwd / qb + depletion(vbe, self.cje, self.vje, self.mje, self.fc);
        let inner = self.cjc * self.xcjc;
        let qbc = D::k(self.tr) * back + depletion(vbc, inner, self.vjc, self.mjc, self.fc);
        let qbx = depletion(p[0] - p[2], self.cjc - inner, self.vjc, self.mjc, self.fc);
        // The substrate is at ground.
        let qcs = depletion(D::k(0.0) - p[2], self.cjs, self.vjs, self.mjs, 0.0);
        (
            [into, ib - into, ic, D::k(0.0) - ib - ic],
            [qbx, qbe + qbc, D::k(0.0) - qbc - qbx - qcs, D::k(0.0) - qbe],
        )
    }
}

/// What is outside, seen from the device's pins.
#[derive(Clone, Debug)]
pub enum Side {
    /// The first is at the carrier, the second at all its harmonics, ohm.
    Ohm([c64; 2]),
    /// A network between a port of so many ohm and the device: ABCD from
    /// the port, at each harmonic from the first.
    Net(f64, Vec<[c64; 4]>),
}

impl Side {
    /// So many ohm at the carrier, 50 at its harmonics.
    pub fn ohm(z: c64) -> Side {
        Side::Ohm([z, wave(50.0, 0.0)])
    }

    /// About 50 ohm, harmonics ended in 50 ohm.
    pub fn gamma(g: c64) -> Side {
        let one = wave(1.0, 0.0);
        Side::Ohm([(one + g) / (one - g) * 50.0, wave(50.0, 0.0)])
    }

    /// Its reflection at the carrier, about 50 ohm.
    pub fn seen(&self) -> c64 {
        gamma(self.behind(1).0)
    }

    /// Impedance back into it, and its open voltage for one volt at the port.
    fn behind(&self, k: usize) -> (c64, c64) {
        match self {
            Side::Ohm(z) => (z[usize::from(k != 1)], wave(1.0, 0.0)),
            Side::Net(z0, n) => {
                let [a, b, c, d] = n[(k - 1).min(n.len() - 1)];
                let u = a + c * *z0;
                ((b + d * *z0) / u, u.inv())
            }
        }
    }

    /// The part of what goes into it at the carrier that reaches its port.
    fn through(&self) -> f64 {
        match self {
            Side::Ohm(_) => 1.0,
            Side::Net(z0, n) => {
                // (Backwards: from the device to the port.)
                let [a, b, c, d] = n[0];
                let v = d * *z0 + b;
                let i = c * *z0 + a;
                z0 / (v * i.conj()).re
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bias {
    /// Collector's supply, V.
    pub vcc: f64,
    /// Current without a signal, A.
    pub ic: f64,
}

/// One way it is driven.
#[derive(Clone, Copy, Debug)]
pub struct Point {
    /// What the source could give, dBm.
    pub drive: f64,
    /// Into the load (at a network's port), dBm.
    pub out: f64,
    /// `out` less `drive`, dB.
    pub gain: f64,
    /// (Power out less power in) by the supplies', %.
    pub pae: f64,
    /// Of the supplies' power, %.
    pub efficiency: f64,
    /// The collector's direct current, A.
    pub ic: f64,
    /// What the source sees at the carrier, ohm (at the device's pin).
    pub zin: c64,
    /// Of what the source gives, how much comes back, dB.
    pub back: f64,
    /// The second and third harmonic at the load, dB below the carrier.
    pub harmonics: [f64; 2],
}

/// The transistor with its supplies: a test bench.
#[derive(Clone, Debug)]
pub struct Bench {
    pub device: Device,
    pub bias: Bias,
    /// Carrier, GHz.
    pub f: f64,
    /// In series with the base, ohm: against oscillation.
    pub steady: f64,
    /// The base's supply, V: found for the current asked for.
    pub vbb: f64,
    /// Harmonics counted.
    pub harmonics: usize,
}

/// The two feeds' coils (H) and the capacitors that keep the direct
/// current in (F).
pub const FEED: f64 = 1e-6;
pub const BLOCK: f64 = 1e-6;

/// All that is linear at one frequency, as the device's four places see it.
struct Round {
    y: [[c64; 4]; 4],
    j: [c64; 4],
    /// The other unknowns: with the device's places at 0, and for one volt
    /// at each.
    rest: Vec<c64>,
    by: Vec<[c64; 4]>,
}

struct Places {
    names: HashMap<String, usize>,
}

impl Places {
    /// 0 is ground; 1 to 4 the device's own.
    fn at(&mut self, n: &str) -> usize {
        if n == "0" {
            return 0;
        }
        let k = self.names.len() + 5;
        *self.names.entry(n.into()).or_insert(k)
    }
}

/// The unknowns that are read afterwards.
#[derive(Clone, Copy, Default)]
struct Read {
    pin: usize,
    pout: usize,
    icc: usize,
    ibb: usize,
}

/// Volts at the device's places: each direct, then harmonics' peaks.
type Volts = Vec<[c64; 4]>;

impl Bench {
    /// Its base supply set for the current asked for.
    pub fn new(device: Device, bias: Bias, f: f64, steady: f64) -> Result<Bench, String> {
        if !(bias.vcc > 0.0 && bias.ic > 0.0 && f > 0.0 && steady >= 0.0) {
            return Err("Supply, current and frequency: above 0.".into());
        }
        let mut b = Bench {
            device,
            bias,
            f,
            steady,
            vbb: 0.0,
            harmonics: 9,
        };
        let (mut lo, mut hi) = (0.2, 1.4);
        let mut last = None;
        for _ in 0..50 {
            b.vbb = 0.5 * (lo + hi);
            let (v, read, round) = b.rest(last.as_ref())?;
            let i = -current(&round, &v[0], read.icc).re;
            if i > bias.ic {
                hi = b.vbb;
            } else {
                lo = b.vbb;
            }
            last = Some(v);
        }
        if hi > 1.399 {
            return Err(format!(
                "{} never carries {:.1} mA.",
                b.device.name,
                bias.ic * 1e3
            ));
        }
        Ok(b)
    }

    /// `push`: volts behind the source's impedance, and behind the load's.
    fn round(&self, k: usize, source: &Side, load: &Side, push: [c64; 2]) -> (Round, Read) {
        let mut p = Places {
            names: HashMap::new(),
        };
        let w = 2.0 * PI * self.f * 1e9 * k as f64;
        // From, to, admittance; from, to, henry; from, to, volts.
        let mut ys: Vec<(usize, usize, c64)> = Vec::new();
        let mut ls: Vec<(usize, usize, f64, c64)> = Vec::new();
        let none = wave(0.0, 0.0);
        let d = &self.device;
        let g = |r: f64| wave(1.0 / r.max(1e-4), 0.0);
        // Emitter pins are ground.
        let pin = |p: &mut Places, n: &str| {
            if d.pins[2..].iter().any(|e| e == n) {
                0
            } else {
                p.at(n)
            }
        };
        for q in &d.parts {
            let (a, b) = (pin(&mut p, &q.at[0]), pin(&mut p, &q.at[1]));
            match q.kind {
                'R' => ys.push((a, b, g(q.v))),
                'C' => ys.push((a, b, wave(0.0, w * q.v))),
                _ => ls.push((a, b, q.v, none)),
            }
        }
        let [c, b, e] = [0, 1, 2].map(|i| pin(&mut p, &d.q[i]));
        // The device's own places: 1 the base outside, 2 within, 3 the
        // collector, 4 the emitter within.
        ys.push((b, 1, g(1e-4)));
        ys.push((c, 3, g(d.bjt.rc)));
        ys.push((e, 4, g(d.bjt.re)));
        let (cp, bp) = (pin(&mut p, &d.pins[0]), pin(&mut p, &d.pins[1]));
        let near = p.at("near the base");
        ys.push((near, bp, g(self.steady)));
        let feeds = [p.at("supply c"), p.at("supply b")];
        ls.push((feeds[0], cp, FEED, none));
        ls.push((feeds[1], near, FEED, none));
        let dc = |v: f64| if k == 0 { wave(v, 0.0) } else { none };
        let icc = ls.len();
        ls.push((feeds[0], 0, 0.0, dc(self.bias.vcc)));
        ls.push((feeds[1], 0, 0.0, dc(self.vbb)));
        // Source and load, past their capacitors.
        let (i, o) = (p.at("source"), p.at("load"));
        ys.push((i, near, wave(0.0, w * BLOCK)));
        ys.push((o, cp, wave(0.0, w * BLOCK)));
        let mut into = [none; 2];
        if k == 0 {
            ys.push((i, 0, g(50.0)));
            ys.push((o, 0, g(50.0)));
        } else {
            let (z, v) = source.behind(k);
            ys.push((i, 0, z.inv()));
            into = [push[0] * v / z, push[1] / load.behind(k).0];
            ys.push((o, 0, load.behind(k).0.inv()));
        }
        let n = p.names.len();
        let all = 5 + n + ls.len();
        let mut a = vec![vec![none; all]; all];
        for (x, y, v) in ys {
            a[x][x] += v;
            a[y][y] += v;
            a[x][y] -= v;
            a[y][x] -= v;
        }
        let mut s = vec![none; all];
        for (m, (x, y, l, v)) in ls.iter().enumerate() {
            let m = 5 + n + m;
            let one = wave(1.0, 0.0);
            a[*x][m] += one;
            a[*y][m] -= one;
            a[m][*x] += one;
            a[m][*y] -= one;
            a[m][m] -= wave(0.0, w * l);
            s[m] = *v;
        }
        s[i] += into[0];
        s[o] += into[1];
        for (q, r) in a.iter_mut().enumerate().skip(1).take(4 + n) {
            r[q] += wave(1e-12, 0.0);
        }
        // The rest in terms of the device's places.
        let m = all - 5;
        let mut t = vec![vec![none; m + 5]; m];
        for (q, r) in t.iter_mut().enumerate() {
            r[..m].copy_from_slice(&a[q + 5][5..]);
            r[m] = s[q + 5];
            for z in 0..4 {
                r[m + 1 + z] = -a[q + 5][z + 1];
            }
        }
        solve(&mut t);
        let rest: Vec<c64> = t.iter().map(|r| r[m]).collect();
        let by: Vec<[c64; 4]> = (t.iter())
            .map(|r| std::array::from_fn(|z| r[m + 1 + z]))
            .collect();
        let mut out = Round {
            y: [[none; 4]; 4],
            j: [none; 4],
            rest,
            by,
        };
        for q in 0..4 {
            out.j[q] = s[q + 1];
            for z in 0..4 {
                out.y[q][z] = a[q + 1][z + 1];
            }
            for h in 0..m {
                let v = a[q + 1][h + 5];
                if v != none {
                    out.j[q] -= v * out.rest[h];
                    for z in 0..4 {
                        out.y[q][z] += v * out.by[h][z];
                    }
                }
            }
        }
        let read = Read {
            pin: i - 5,
            pout: o - 5,
            icc: n + icc,
            ibb: n + icc + 1,
        };
        (out, read)
    }

    /// Without a signal.
    fn rest(&self, from: Option<&Volts>) -> Result<(Volts, Read, Round), String> {
        let none = wave(0.0, 0.0);
        let quiet = Side::gamma(none);
        let (r, read) = self.round(0, &quiet, &quiet, [none; 2]);
        let start = from.cloned().unwrap_or_else(|| {
            let b = wave(self.vbb.min(0.7), 0.0);
            vec![[b, b, wave(self.bias.vcc, 0.0), none]]
        });
        let v = self.balance(std::slice::from_ref(&r), start)?;
        Ok((v, read, r))
    }

    /// Makes the device's currents and those round it agree.
    fn balance(&self, round: &[Round], mut v: Volts) -> Result<Volts, String> {
        let h = round.len() - 1;
        let n = if h == 0 {
            1
        } else {
            (8 * h).next_power_of_two()
        };
        let width = 2 * h + 1;
        let w = 2.0 * PI * self.f * 1e9;
        // 1, cos, -sin, ...: how each unknown moves in time.
        let shape: Vec<Vec<f64>> = (0..width)
            .map(|m| {
                (0..n)
                    .map(|t| {
                        let a = 2.0 * PI * (m.div_ceil(2) * t % n) as f64 / n as f64;
                        match m {
                            0 => 1.0,
                            _ if m % 2 == 1 => a.cos(),
                            _ => -a.sin(),
                        }
                    })
                    .collect()
            })
            .collect();
        let unknown = |m: usize, z: usize| z * width + m;
        let size = 4 * width;
        for _ in 0..120 {
            let now: Vec<[f64; 4]> = (0..n)
                .map(|t| {
                    std::array::from_fn(|z| {
                        (0..width)
                            .map(|m| part(&v, m, z) * shape[m][t])
                            .sum::<f64>()
                    })
                })
                .collect();
            let at: Vec<([D; 4], [D; 4])> = now.iter().map(|v| self.device.bjt.at(*v)).collect();
            let mut a = vec![vec![0.0; size + 1]; size];
            // A wave in time as the parts of its harmonics.
            let seen = |of: &dyn Fn(usize) -> f64, m: usize| {
                let s: f64 = (0..n).map(|t| of(t) * shape[m][t]).sum();
                s * if m == 0 { 1.0 } else { 2.0 } / n as f64
            };
            for z in 0..4 {
                let i: Vec<f64> = (0..width).map(|m| seen(&|t| at[t].0[z].v(), m)).collect();
                let q: Vec<f64> = (0..width).map(|m| seen(&|t| at[t].1[z].v(), m)).collect();
                for k in 0..=h {
                    let r = &round[k];
                    let mut o = -r.j[z];
                    for (y, v) in r.y[z].iter().zip(&v[k]) {
                        o += y * v;
                    }
                    if k == 0 {
                        o += wave(i[0], 0.0);
                    } else {
                        let (c, s) = (2 * k - 1, 2 * k);
                        o += wave(i[c], i[s]) + wave(0.0, w * k as f64) * wave(q[c], q[s]);
                        a[unknown(2 * k, z)][size] = -o.im;
                    }
                    a[unknown((2 * k).saturating_sub(1), z)][size] = -o.re;
                }
            }
            for z in 0..4 {
                for y in 0..4 {
                    let g: Vec<f64> = at.iter().map(|a| a.0[z].0[y + 1]).collect();
                    let c: Vec<f64> = at.iter().map(|a| a.1[z].0[y + 1]).collect();
                    let (some_g, some_c) =
                        (g.iter().any(|v| *v != 0.0), c.iter().any(|v| *v != 0.0));
                    for m in 0..width {
                        for (l, by) in shape.iter().enumerate() {
                            let mut add = 0.0;
                            if some_g {
                                add += seen(&|t| g[t] * by[t], m);
                            }
                            // j k w times a charge: its parts change places.
                            if some_c && m > 0 {
                                let k = m.div_ceil(2);
                                let (other, sign) = if m % 2 == 1 {
                                    (m + 1, -1.0)
                                } else {
                                    (m - 1, 1.0)
                                };
                                add += sign * w * k as f64 * seen(&|t| c[t] * by[t], other);
                            }
                            a[unknown(m, z)][unknown(l, y)] += add;
                        }
                    }
                }
            }
            for (k, r) in round.iter().enumerate() {
                for z in 0..4 {
                    for y in 0..4 {
                        let g = r.y[z][y];
                        if k == 0 {
                            a[unknown(0, z)][unknown(0, y)] += g.re;
                            continue;
                        }
                        let (c, s) = (2 * k - 1, 2 * k);
                        a[unknown(c, z)][unknown(c, y)] += g.re;
                        a[unknown(c, z)][unknown(s, y)] -= g.im;
                        a[unknown(s, z)][unknown(c, y)] += g.im;
                        a[unknown(s, z)][unknown(s, y)] += g.re;
                    }
                }
            }
            solve_real(&mut a);
            let x: Vec<f64> = a.iter().map(|r| r[size]).collect();
            if x.iter().any(|v| !v.is_finite()) {
                break;
            }
            // No junction jumps far in one step.
            let far = (0..n)
                .map(|t| {
                    let d: [f64; 4] = std::array::from_fn(|z| {
                        (0..width).map(|m| x[unknown(m, z)] * shape[m][t]).sum()
                    });
                    (d[1] - d[3]).abs().max(0.3 * (d[1] - d[2]).abs())
                })
                .fold(0.0, f64::max);
            let part = (0.15 / far).min(1.0);
            for (k, v) in v.iter_mut().enumerate() {
                for (z, v) in v.iter_mut().enumerate() {
                    *v += if k == 0 {
                        wave(part * x[unknown(0, z)], 0.0)
                    } else {
                        wave(part * x[unknown(2 * k - 1, z)], part * x[unknown(2 * k, z)])
                    };
                }
            }
            if x.iter().all(|v| v.abs() < 1e-9) {
                return Ok(v);
            }
        }
        Err("The harmonic balance did not settle.".into())
    }

    /// Driven by a source that can give `drive` dBm. `from`: the volts of a
    /// case near this one.
    fn driven(
        &self,
        source: &Side,
        load: &Side,
        drive: f64,
        from: Option<&Volts>,
    ) -> Result<(Point, Volts), String> {
        let h = self.harmonics;
        let none = wave(0.0, 0.0);
        let watts = |dbm: f64| 10f64.powf(dbm / 10.0 - 3.0);
        // Peak volts behind the source's impedance (or the port's ohm).
        let ohm = match source {
            Side::Ohm(z) => z[0].re,
            Side::Net(z, _) => *z,
        };
        let peak = |dbm: f64| (8.0 * watts(dbm) * ohm).sqrt();
        let mut round = Vec::new();
        let mut read = Read::default();
        for k in 0..=h {
            let v = if k == 1 { wave(peak(drive), 0.0) } else { none };
            let (r, o) = self.round(k, source, load, [v, none]);
            read = o;
            round.push(r);
        }
        let told = |round: &[Round], v: Volts| {
            let p = self.told(round, read, source, load, drive, peak(drive), &v);
            (p, v)
        };
        if let Some(v) = from {
            if let Ok(v) = self.balance(&round, v.clone()) {
                return Ok(told(&round, v));
            }
        }
        // Up from nothing.
        let mut v = self.rest(None)?.0;
        v.resize(h + 1, [none; 4]);
        let (mut at, mut step) = ((drive - 40.0).min(-30.0), 10.0);
        loop {
            let (r, _) = self.round(1, source, load, [wave(peak(at), 0.0), none]);
            round[1] = r;
            match self.balance(&round, v.clone()) {
                Ok(n) => {
                    v = n;
                    if at >= drive {
                        return Ok(told(&round, v));
                    }
                    at = (at + step).min(drive);
                }
                Err(e) => {
                    if step < 0.3 {
                        return Err(e);
                    }
                    at -= step;
                    step /= 2.0;
                    at = (at + step).min(drive);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn told(
        &self,
        round: &[Round],
        read: Read,
        source: &Side,
        load: &Side,
        drive: f64,
        peak: f64,
        v: &Volts,
    ) -> Point {
        let dbm = |w: f64| 10.0 * w.max(1e-30).log10() + 30.0;
        let into = |k: usize| {
            let u = current(&round[k], &v[k], read.pout);
            0.5 * u.norm_sqr() * load.behind(k).0.inv().re
        };
        let out = into(1) * load.through();
        let (z, open) = source.behind(1);
        let u = current(&round[1], &v[1], read.pin);
        let i = (open * peak - u) / z;
        // At the source, or at its network's port.
        let (v1, i1, zs) = match source {
            Side::Ohm(_) => (u, i, z),
            Side::Net(z0, n) => {
                let [a, b, c, d] = n[0];
                (a * u + b * i, c * u + d * i, wave(*z0, 0.0))
            }
        };
        let given = 0.5 * (v1 * i1.conj()).re;
        let back = (v1 - zs.conj() * i1) / (v1 + zs * i1);
        let icc = -current(&round[0], &v[0], read.icc).re;
        let ibb = -current(&round[0], &v[0], read.ibb).re;
        let dc = self.bias.vcc * icc + self.vbb * ibb;
        Point {
            drive,
            out: dbm(out),
            gain: dbm(out) - drive,
            pae: 100.0 * (out - given) / dc,
            efficiency: 100.0 * out / dc,
            ic: icc,
            zin: u / i,
            back: 10.0 * back.norm_sqr().max(1e-20).log10(),
            harmonics: [2, 3].map(|k| {
                if k < round.len() {
                    dbm(into(1)) - dbm(into(k))
                } else {
                    0.0
                }
            }),
        }
    }

    /// How it is driven with this source and load, at each of the drives
    /// (dBm, rising).
    pub fn sweep(&self, source: &Side, load: &Side, drives: &[f64]) -> Result<Vec<Point>, String> {
        let mut last: Option<Volts> = None;
        (drives.iter())
            .map(|d| {
                let (p, v) = self.driven(source, load, *d, last.as_ref())?;
                last = Some(v);
                Ok(p)
            })
            .collect()
    }

    /// Each load reflection (about 50 ohm) tried, harmonics in 50 ohm.
    pub fn pull(&self, source: &Side, drive: f64, loads: &[c64]) -> Vec<Result<Point, String>> {
        let rows = loads.len().div_ceil(8).max(1);
        std::thread::scope(|t| {
            let jobs: Vec<_> = (loads.chunks(rows))
                .map(|c| {
                    t.spawn(move || {
                        let mut last: Option<Volts> = None;
                        (c.iter())
                            .map(|g| {
                                let r = self.driven(source, &Side::gamma(*g), drive, last.as_ref());
                                let (p, v) = r?;
                                last = Some(v);
                                Ok(p)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            jobs.into_iter()
                .flat_map(|j| j.join().unwrap_or_default())
                .collect()
        })
    }

    /// Whether it oscillates by itself between these sides (each as it is at
    /// a frequency, GHz), and about where. Harmonic balance cannot tell: it
    /// finds the quiet state too when that would not last. The determinant
    /// of all its equations, over that with the transistor's gain gone, goes
    /// round 0 once for each way it grows (Platzker's normalised determinant).
    pub fn oscillates(&self, sides: &dyn Fn(f64) -> [Side; 2]) -> Result<Option<f64>, String> {
        let v = self.rest(None)?.0;
        let (i, q) = self.device.bjt.at(v[0].map(|v| v.re));
        // The lesser of what two places do to each other: that without gain.
        let tame = |z: usize, y: usize| i[z].0[y + 1].max(i[y].0[z + 1]).min(0.0);
        let mut b = self.clone();
        let mut at = |f: f64| {
            b.f = f;
            let w = 2.0 * PI * f * 1e9;
            let [s, l] = sides(f);
            let y = b.round(1, &s, &l, [wave(0.0, 0.0); 2]).0.y;
            let with = |own: &dyn Fn(usize, usize) -> c64| {
                determinant(std::array::from_fn(|z| {
                    std::array::from_fn(|k| y[z][k] + own(z, k))
                }))
            };
            let full = with(&|z, k| wave(i[z].0[k + 1], w * q[z].0[k + 1]));
            let quiet = with(&|z, k| {
                let g = if z == k {
                    -(0..4).filter(|k| *k != z).map(|k| tame(z, k)).sum::<f64>()
                } else {
                    tame(z, k)
                };
                wave(g, w * 0.5 * (q[z].0[k + 1] + q[k].0[z + 1]))
            });
            full / quiet
        };
        let (mut f, mut last) = (1e-6, at(1e-6));
        let (mut step, mut round, mut most) = (0.01, 0.0, (0.0, 0.0));
        while f < 100.0 {
            let next = at(f * (1.0 + step));
            let d = (next * last.conj()).arg();
            // Closer together where it turns fast.
            if d.abs() > 0.2 && step > 1e-7 {
                step /= 2.0;
                continue;
            }
            round += d;
            f *= 1.0 + step;
            if d.abs() / step > most.0 {
                most = (d.abs() / step, f);
            }
            last = next;
            if d.abs() < 0.05 {
                step = (step * 1.6).min(0.01);
            }
        }
        // Half of each round belongs to the frequencies below 0.
        Ok((round.abs() > 0.75 * PI).then_some(most.1))
    }

    /// For small signals: S about 50 ohm between base and collector, S11,
    /// S12, S21, S22, supplies and capacitors at the ports.
    pub fn small(&self, fs: &[f64]) -> Result<Vec<(f64, [c64; 4])>, String> {
        let v = self.rest(None)?.0;
        let (i, q) = self.device.bjt.at(v[0].map(|v| v.re));
        let none = wave(0.0, 0.0);
        let even = Side::gamma(none);
        Ok(fs
            .iter()
            .map(|f| {
                let mut b = self.clone();
                b.f = *f;
                let w = 2.0 * PI * f * 1e9;
                // One volt behind 50 ohm, at either side.
                let one = |push: [f64; 2]| {
                    let (r, read) = b.round(1, &even, &even, push.map(|v| wave(v, 0.0)));
                    let mut a: Vec<Vec<c64>> = (0..4)
                        .map(|z| {
                            let own = |y| r.y[z][y] + wave(i[z].0[y + 1], w * q[z].0[y + 1]);
                            (0..4).map(own).chain([r.j[z]]).collect()
                        })
                        .collect();
                    solve(&mut a);
                    let v = std::array::from_fn(|z| a[z][4]);
                    [read.pin, read.pout].map(|k| current(&r, &v, k) * 2.0)
                };
                let ([a, b], [c, d]) = (one([1.0, 0.0]), one([0.0, 1.0]));
                (*f, [a - 1.0, c, b, d - 1.0])
            })
            .collect())
    }
}

fn determinant(mut a: [[c64; 4]; 4]) -> c64 {
    let mut d = wave(1.0, 0.0);
    for i in 0..4 {
        let big = |k: &usize| a[*k][i].norm_sqr();
        let p = (i..4).max_by(|x, y| big(x).total_cmp(&big(y))).unwrap_or(i);
        if p != i {
            a.swap(i, p);
            d = -d;
        }
        d *= a[i][i];
        let own = a[i];
        for r in a.iter_mut().skip(i + 1) {
            let f = r[i] / own[i];
            for (v, w) in r.iter_mut().zip(own) {
                *v -= f * w;
            }
        }
    }
    d
}

/// An unknown outside the device.
fn current(r: &Round, v: &[c64; 4], k: usize) -> c64 {
    (0..4).fold(r.rest[k], |s, z| s + r.by[k][z] * v[z])
}

/// The `m`th of an unknown's numbers: direct, then real and imaginary.
fn part(v: &Volts, m: usize, z: usize) -> f64 {
    let c = v[m.div_ceil(2)][z];
    if m == 0 || m % 2 == 1 {
        c.re
    } else {
        c.im
    }
}

/// Elimination, answers left in the columns past the square.
macro_rules! solver {
    ($name:ident, $t:ty, $big:expr) => {
        fn $name(a: &mut [Vec<$t>]) {
            let n = a.len();
            for i in 0..n {
                let big = |k: &usize| $big(&a[*k][i]);
                let p = (i..n).max_by(|x, y| big(x).total_cmp(&big(y))).unwrap_or(i);
                a.swap(i, p);
                let at = a[i][i];
                for v in &mut a[i][i..] {
                    *v /= at;
                }
                let own = std::mem::take(&mut a[i]);
                for (k, r) in a.iter_mut().enumerate() {
                    if k != i && $big(&r[i]) != 0.0 {
                        let f = r[i];
                        for (v, w) in r[i..].iter_mut().zip(&own[i..]) {
                            *v -= f * *w;
                        }
                    }
                }
                a[i] = own;
            }
        }
    };
}
solver!(solve, c64, |v: &c64| v.norm_sqr());
solver!(solve_real, f64, |v: &f64| v.abs());

/// Load reflections that cover the chart up to `most`, `rings` steps out.
pub fn grid(most: f64, rings: usize) -> Vec<c64> {
    let d = most / rings.max(1) as f64;
    let n = (rings as f64 * 1.16).ceil() as i32;
    let mut o = Vec::new();
    // Three neighbours are equally far apart; to and fro, so that each is
    // next to the one before.
    for i in -n..=n {
        let y = f64::from(i) * d * 0.75f64.sqrt();
        let half = if i % 2 == 0 { 0.0 } else { 0.5 };
        let mut row: Vec<c64> = (-n..=n)
            .map(|k| wave((f64::from(k) + half) * d, y))
            .filter(|g| g.norm_sqr() <= most * most * 1.0001)
            .collect();
        if i % 2 != 0 {
            row.reverse();
        }
        o.extend(row);
    }
    o
}

/// What the load is chosen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    Power,
    Efficiency,
    /// As much of each as goes together.
    Both,
}

impl Goal {
    pub const ALL: [(&'static str, Goal, &'static str); 3] = [
        ("power", Goal::Power, "Most power"),
        ("efficiency", Goal::Efficiency, "Most efficiency"),
        ("both", Goal::Both, "Between the two"),
    ];
}

/// A load pull: every load tried, and the ones that are best.
#[derive(Clone, Debug)]
pub struct Pulled {
    pub bench: Bench,
    pub drive: f64,
    /// The source (ohm): what matches the device at its chosen load.
    pub source: c64,
    /// Reflections about 50 ohm and what came of them.
    pub tried: Vec<(c64, Point)>,
    /// For the most power, for the most efficiency, and for the goal.
    pub best: [(c64, Point); 3],
}

/// A reflection about 50 ohm as an impedance, and back.
pub fn ohm(g: c64) -> c64 {
    (g + 1.0) / (wave(1.0, 0.0) - g) * 50.0
}

pub fn gamma(z: c64) -> c64 {
    (z - 50.0) / (z + 50.0)
}

fn conjugate(z: c64) -> Side {
    // (A source of nearly nothing would only be a number.)
    Side::Ohm([wave(z.re.max(1.0), -z.im), wave(50.0, 0.0)])
}

impl Bench {
    /// Tries loads all over the chart with `drive` dBm on offer, the source
    /// matched to what the device then is, and closes in on the best.
    pub fn load_pull(&self, drive: f64, goal: Goal, rings: usize) -> Result<Pulled, String> {
        let loads = grid(0.9, rings);
        let start = [wave(0.0, 0.0), wave(-0.3, 0.2)];
        let mut source = Side::gamma(wave(0.0, 0.0));
        // The source first, as the load and it change each other little.
        for g in start {
            let (p, _) = self.driven(&source, &Side::gamma(g), drive, None)?;
            if p.zin.re > 0.0 {
                source = conjugate(p.zin);
            }
        }
        let score = |p: &Point, by: Goal, top: [f64; 2]| match by {
            Goal::Power => p.out,
            Goal::Efficiency => p.pae,
            // 1 dB of power counts as 5 % of efficiency.
            Goal::Both => (p.out - top[0]) * 5.0 + p.pae - top[1],
        };
        let mut out = None;
        for round in 0..3 {
            let coarse = if round == 2 {
                loads.clone()
            } else {
                grid(0.85, 4)
            };
            let tried: Vec<(c64, Point)> = (coarse.iter())
                .zip(self.pull(&source, drive, &coarse))
                .filter_map(|(g, p)| Some((*g, p.ok()?)))
                .filter(|(_, p)| p.out.is_finite() && p.pae.is_finite())
                .collect();
            if tried.len() * 2 < coarse.len() {
                return Err("The harmonic balance settled for too few loads.".into());
            }
            let top = [
                tried.iter().map(|t| t.1.out).fold(f64::MIN, f64::max),
                tried.iter().map(|t| t.1.pae).fold(f64::MIN, f64::max),
            ];
            let best = |by: Goal| -> Result<(c64, Point), String> {
                let mut b = *(tried.iter())
                    .max_by(|a, b| score(&a.1, by, top).total_cmp(&score(&b.1, by, top)))
                    .ok_or("No load was tried.")?;
                let mut d = 0.85 / if round == 2 { rings as f64 } else { 4.0 } * 0.6;
                while d > 0.004 {
                    let near: Vec<c64> = (0..6)
                        .map(|i| (PI / 3.0 * f64::from(i)).sin_cos())
                        .map(|(s, c)| b.0 + wave(d * c, d * s))
                        .filter(|g| g.norm_sqr() < 0.9025)
                        .collect();
                    let next = (near.iter().zip(self.pull(&source, drive, &near)))
                        .filter_map(|(g, p)| Some((*g, p.ok()?)))
                        .max_by(|a, b| score(&a.1, by, top).total_cmp(&score(&b.1, by, top)));
                    match next {
                        Some(n) if score(&n.1, by, top) > score(&b.1, by, top) => b = n,
                        _ => d *= 0.5,
                    }
                }
                Ok(b)
            };
            let chosen = best(goal)?;
            if round == 2 {
                let z = match source {
                    Side::Ohm(z) => z[0],
                    Side::Net(..) => wave(50.0, 0.0),
                };
                let ends = [best(Goal::Power)?, best(Goal::Efficiency)?, chosen];
                out = Some(Pulled {
                    bench: self.clone(),
                    drive,
                    source: z,
                    tried,
                    best: ends,
                });
            } else {
                for _ in 0..3 {
                    let (p, _) = self.driven(&source, &Side::gamma(chosen.0), drive, None)?;
                    if p.zin.re > 0.0 {
                        source = conjugate(p.zin);
                    }
                }
            }
        }
        out.ok_or("No load was tried.".into())
    }
}

/// Where the gain has fallen by 1 dB from its first value: drive and power
/// out, dBm.
pub fn compression(p: &[Point]) -> Option<[f64; 2]> {
    let most = p.first()?.gain - 1.0;
    p.windows(2)
        .find(|w| w[0].gain >= most && w[1].gain < most)
        .map(|w| {
            let u = (w[0].gain - most) / (w[0].gain - w[1].gain);
            let mid = |a: f64, b: f64| a + (b - a) * u;
            [mid(w[0].drive, w[1].drive), mid(w[0].out, w[1].out)]
        })
}

/// Something over the loads tried, smoothed onto a square of `N` by `N`
/// reflections from -0.9 to 0.9, to draw lines of equal value.
pub struct Field(Vec<Option<f64>>);

impl Field {
    const N: usize = 61;

    fn g(i: usize) -> f64 {
        -0.9 + 1.8 * i as f64 / (Field::N - 1) as f64
    }

    pub fn new(tried: &[(c64, Point)], of: fn(&Point) -> f64) -> Field {
        let near = (0.9 * 0.9 * 3.6 / tried.len().max(1) as f64).max(1e-6);
        let one = |x: f64, y: f64| {
            if x.hypot(y) > 0.905 {
                return None;
            }
            // A curved surface through the loads about it.
            let mut a = vec![vec![0.0; 7]; 6];
            for (g, p) in tried {
                let (u, v) = (g.re - x, g.im - y);
                let w = (-(u * u + v * v) / near).exp();
                if w < 1e-6 {
                    continue;
                }
                let t = [1.0, u, v, u * u, u * v, v * v];
                for (r, m) in a.iter_mut().zip(t) {
                    for (c, n) in r.iter_mut().zip(t.into_iter().chain([of(p)])) {
                        *c += w * m * n;
                    }
                }
            }
            solve_real(&mut a);
            Some(a[0][6]).filter(|v| v.is_finite())
        };
        let n = Field::N;
        Field(
            (0..n * n)
                .map(|k| one(Field::g(k % n), Field::g(k / n)))
                .collect(),
        )
    }

    /// Where it is `level`, as short straight pieces.
    pub fn at(&self, level: f64) -> Vec<[c64; 2]> {
        let n = Field::N;
        let mut o = Vec::new();
        let corner = |i: usize, j: usize| {
            let v = self.0[j * n + i]?;
            Some((wave(Field::g(i), Field::g(j)), v - level))
        };
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let c = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                let c = c.map(|(i, j)| corner(i, j));
                for t in [[0, 1, 2], [0, 2, 3]] {
                    let [Some(a), Some(b), Some(d)] = t.map(|k| c[k]) else {
                        continue;
                    };
                    let cut = |p: (c64, f64), q: (c64, f64)| {
                        ((p.1 < 0.0) != (q.1 < 0.0))
                            .then(|| p.0 + (q.0 - p.0) * wave(p.1 / (p.1 - q.1), 0.0))
                    };
                    let mut e = [cut(a, b), cut(b, d), cut(d, a)].into_iter().flatten();
                    if let (Some(p), Some(q)) = (e.next(), e.next()) {
                        o.push([p, q]);
                    }
                }
            }
        }
        o
    }
}

/// The amplifier: the device between two matching networks.
#[derive(Clone, Debug)]
pub struct Made {
    pub pulled: Pulled,
    pub input: crate::matching::Made,
    pub output: crate::matching::Made,
}

impl Made {
    /// Both networks at a carrier, GHz, as the bench wants them.
    pub fn sides(&self, f: f64) -> [Side; 2] {
        let n = self.pulled.bench.harmonics;
        let of = |m: &crate::matching::Made, turned: bool| {
            let each = |k: usize| {
                let [a, b, c, d] = m.chain(f * k as f64);
                if turned {
                    [d, b, c, a]
                } else {
                    [a, b, c, d]
                }
            };
            Side::Net(50.0, (1..=n).map(each).collect())
        };
        [of(&self.input, false), of(&self.output, true)]
    }

    /// Whether it oscillates, and about where, GHz.
    pub fn oscillates(&self) -> Result<Option<f64>, String> {
        self.pulled.bench.oscillates(&|f| {
            let [a, b, c, d] = self.output.chain(f);
            [
                Side::Net(50.0, vec![self.input.chain(f)]),
                Side::Net(50.0, vec![[d, b, c, a]]),
            ]
        })
    }

    pub fn bench(&self, f: f64) -> Bench {
        Bench {
            f,
            ..self.pulled.bench.clone()
        }
    }

    /// At the pull's drive, the least power (dBm) and efficiency (%) and the
    /// most that comes back (dB) in the band.
    pub fn worst(&self) -> Result<[f64; 3], String> {
        let mut w = [f64::MAX, f64::MAX, f64::MIN];
        for f in self.band() {
            let q = self.sweep(f, &[self.pulled.drive])?[0];
            w = [w[0].min(q.out), w[1].min(q.pae), w[2].max(q.back)];
        }
        Ok(w)
    }

    /// The band's ends and its middle, GHz.
    pub fn band(&self) -> [f64; 3] {
        let a = &self.input.ask;
        [a.lo, a.mid(), a.hi]
    }

    /// What to drive it with to see it compress, dBm.
    pub fn drives(&self) -> Vec<f64> {
        (-20..=(self.pulled.drive.ceil() as i32 + 6))
            .map(f64::from)
            .collect()
    }

    /// The same load pull and amplifier for Keysight ADS, a .bat.
    pub fn ads(&self, name: &str) -> Result<String, String> {
        let q = &self.pulled;
        let grid = grid(0.8, 4);
        let points = q.bench.pull(&Side::ohm(q.source), q.drive, &grid);
        let loads: Vec<_> = (grid.iter().zip(points))
            .filter_map(|(g, p)| Some((*g, p.ok()?)))
            .collect();
        let mut by = Vec::new();
        for f in self.band() {
            by.push((f, self.sweep(f, &self.drives())?));
        }
        Ok(crate::ads::pull(self, &loads, &by, name))
    }

    pub fn sweep(&self, f: f64, drives: &[f64]) -> Result<Vec<Point>, String> {
        let [s, l] = self.sides(f);
        self.bench(f).sweep(&s, &l, drives)
    }
}

/// Amplifiers for a band round what a load pull found, best first; those
/// that would oscillate come last.
pub fn design(p: &Pulled, parts: &crate::matching::Ask) -> Result<Vec<Made>, String> {
    use crate::matching::{self, End};
    let at = |z: c64| End::Fixed([z.re, z.im]);
    let port = End::Fixed([50.0, 0.0]);
    let ins = matching::design(&matching::Ask {
        source: port.clone(),
        load: at(p.source.conj()),
        ..parts.clone()
    })?;
    let outs = matching::design(&matching::Ask {
        source: at(ohm(p.best[2].0).conj()),
        load: port,
        ..parts.clone()
    })?;
    let mut all: Vec<Made> = Vec::new();
    for input in ins.iter().take(3) {
        for output in outs.iter().take(4) {
            all.push(Made {
                pulled: p.clone(),
                input: input.clone(),
                output: output.clone(),
            });
        }
    }
    // By the least of power and efficiency in the band.
    let fs = [parts.lo, parts.mid(), parts.hi];
    let mut scored: Vec<(f64, Made)> = std::thread::scope(|t| {
        let jobs: Vec<_> = (all.chunks(all.len().div_ceil(4).max(1)))
            .map(|c| {
                let fs = &fs;
                t.spawn(move || {
                    (c.iter())
                        .filter_map(|m| {
                            let v = fs.iter().map(|f| {
                                let q = m.sweep(*f, &[p.drive]).ok()?;
                                let back = (q[0].back + 10.0).max(0.0);
                                Some(5.0 * q[0].out + q[0].pae - back)
                            });
                            let least = v.collect::<Option<Vec<f64>>>()?;
                            let n = m.input.parts.len() + m.output.parts.len();
                            let least = least.into_iter().fold(f64::MAX, f64::min);
                            let wild = !matches!(m.oscillates(), Ok(None));
                            let least = least - if wild { 1e6 } else { 0.0 };
                            Some((least - 0.2 * n as f64, m.clone()))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        jobs.into_iter()
            .flat_map(|j| j.join().unwrap_or_default())
            .collect()
    });
    if scored.is_empty() {
        return Err("No network let the harmonic balance settle.".into());
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    Ok(scored.into_iter().map(|m| m.1).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up transistor in a made-up case, as ADS writes it.
    const ADS: &str = "define T1 (C B E)
C:Cp B E C=0.05 pF
L:Lb B b1 L=0.3 nH
L:Le e1 E L=0.05 nH
Q1M:Q1 C b1 e1 Mode=1
model Q1M BJT NPN=1 PNP=0 Is=1e-16 Bf=200 Vaf=80 \\
  Ikf=0.3 Ise=1e-14 Ne=1.9 Br=5 Rb=5 Rbm=2 Re=0.3 Rc=2 \\
  Cje=0.5 pF Cjc=1.5e-013 Tf=4e-12 Xtf=2 Vtf=1.5 Itf=0.2 Tr=1e-10
end T1
";

    fn bench(steady: f64) -> Bench {
        let d = Device::new(ADS, None).unwrap();
        let bias = Bias { vcc: 3.0, ic: 0.02 };
        Bench::new(d, bias, 2.4, steady).unwrap()
    }

    #[test]
    fn a_model_is_read_and_set_to_its_current() {
        let b = bench(10.0);
        assert_eq!(b.device.pins, ["C", "B", "E"]);
        assert!((b.device.parts[0].v - 0.05e-12).abs() < 1e-20);
        assert!((b.device.bjt.cjc - 0.15e-12).abs() < 1e-18);
        let p = b.sweep(
            &Side::ohm(c64::new(50.0, 0.0)),
            &Side::ohm(c64::new(50.0, 0.0)),
            &[-40.0],
        );
        assert!((p.unwrap()[0].ic - 0.02).abs() < 1e-5);
    }

    #[test]
    fn small_drives_give_the_small_signal_gain() {
        let b = bench(10.0);
        let s = b.small(&[2.4]).unwrap()[0].1;
        let even = Side::ohm(c64::new(50.0, 0.0));
        let p = b.sweep(&even, &even, &[-40.0]).unwrap()[0];
        assert!(
            (p.gain - 20.0 * s[2].norm().log10()).abs() < 0.01,
            "{} {}",
            p.gain,
            s[2]
        );
        // What goes in and does not come out is heat, never the reverse.
        let hard = b.sweep(&even, &even, &[-40.0, -15.0, 5.0]).unwrap();
        assert!(hard
            .iter()
            .all(|p| p.efficiency < 100.0 && p.pae < p.efficiency));
        assert!(hard[2].gain < p.gain - 1.0);
    }

    #[test]
    fn the_best_loads_are_the_best_of_all_tried() {
        let q = bench(10.0).load_pull(-2.0, Goal::Both, 5).unwrap();
        let most = |v: fn(&Point) -> f64| q.tried.iter().map(|t| v(&t.1)).fold(f64::MIN, f64::max);
        assert!(q.best[0].1.out >= most(|p| p.out) - 1e-6);
        assert!(q.best[1].1.pae >= most(|p| p.pae) - 1e-6);
    }

    #[test]
    fn lines_of_equal_value_are_where_they_should() {
        // A bowl about 0.2 - 0.1j: its lines are circles.
        let q = bench(10.0).sweep(
            &Side::gamma(wave(0.0, 0.0)),
            &Side::gamma(wave(0.0, 0.0)),
            &[-20.0],
        );
        let p = q.unwrap()[0];
        let mid = wave(0.2, -0.1);
        let tried: Vec<_> = (grid(0.9, 7).into_iter())
            .map(|g| {
                let out = 10.0 - 8.0 * (g - mid).norm_sqr();
                (g, Point { out, ..p })
            })
            .collect();
        let l = Field::new(&tried, |p| p.out).at(9.0);
        assert!(l.len() > 50);
        for g in l.iter().flatten() {
            assert!(((g - mid).norm() - 0.125f64.sqrt()).abs() < 0.002);
        }
    }

    #[test]
    fn it_oscillates_with_a_tuned_base_and_not_with_50_ohm() {
        let b = bench(0.0);
        let even = |_: f64| [Side::gamma(wave(0.0, 0.0)), Side::gamma(wave(0.0, 0.0))];
        assert_eq!(b.oscillates(&even).unwrap(), None);
        // Coils to ground at both sides: tuned base, tuned collector.
        let coil = |f: f64, nh: f64| wave(0.05, 2.0 * PI * f * nh);
        let tuned = |f: f64| [Side::ohm(coil(f, 8.0)), Side::ohm(coil(f, 8.0))];
        let f = b.oscillates(&tuned).unwrap().expect("it should");
        assert!((0.5..10.0).contains(&f), "{f}");
    }
}
