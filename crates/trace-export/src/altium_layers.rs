//! The layer tables and 3D view of an Altium board record.
//!
//! Altium keeps the stack three times over (its forms of versions 19, 8 and
//! older), each layer under one id in all of them, and parts the board
//! record into sections that begin with `RECORD=Board`. The 3D view builds
//! the board's body from these: without them it draws the copper alone.
use crate::altium::p;

type Props = Vec<(String, String)>;

/// Begins the next section of a board record.
pub(crate) fn section(v: &mut Props) {
    if let Some((_, last)) = v.last_mut() {
        last.push('\r');
    }
    v.push(p("RECORD", "Board"));
}

/// The checksum Altium keeps of an embedded model: each byte times its
/// place, the first counted once.
pub(crate) fn checksum(step: &[u8]) -> u32 {
    step.iter().enumerate().fold(0u32, |s, (i, &b)| {
        s.wrapping_add(u32::from(b).wrapping_mul((i as u32).max(1)))
    })
}

const MID: u32 = 0x0100_0001;
const PLANE: u32 = 0x0101_0000;
const MECH: u32 = 0x0102_0000;
const SYSTEM: u32 = 0x0103_0000;

/// A layer no part of the stack: its number in Altium 19's form and name.
fn system() -> [(u32, &'static str); 12] {
    [
        (15, "Multi-Layer"),
        (16, "Connections"),
        (17, "Background"),
        (18, "DRC Error Markers"),
        (26, "DRC Detail Markers"),
        (19, "Selections"),
        (20, "Visible Grid 1"),
        (21, "Visible Grid 2"),
        (22, "Pad Holes"),
        (23, "Via Holes"),
        (24, "Top Pad Master"),
        (25, "Bottom Pad Master"),
    ]
    .map(|(n, s)| (SYSTEM + n, s))
}

/// What the board says of its layers beside the stack itself.
pub(crate) struct Layers<'a> {
    /// `V9_STACK_LAYERn_` records, already written.
    pub stack: &'a [(String, String)],
    /// Mechanical layers in use (1 to 16).
    pub mech: &'a [u8],
    /// A fresh id.
    pub guid: &'a mut dyn FnMut() -> String,
}

impl Layers<'_> {
    /// Every layer of the program (`V9_CACHE_LAYERn_`), then the stack again
    /// with the layers beside it in the form of version 8 (`LAYER_V8_n`).
    pub(crate) fn write(self, master: &[(String, String)]) -> Props {
        let mut stack: Vec<Vec<(&str, &str)>> = Vec::new();
        for (k, v) in self.stack {
            let Some((n, rest)) = k
                .strip_prefix("V9_STACK_LAYER")
                .and_then(|k| k.split_once('_'))
            else {
                continue;
            };
            let n: usize = n.parse().unwrap_or(0);
            stack.resize(stack.len().max(n + 1), Vec::new());
            stack[n].push((rest, v));
        }
        let has = |id: u32| {
            let id = id.to_string();
            stack
                .iter()
                .any(|l| l.iter().any(|&(k, v)| k == "LAYERID" && v == id))
        };
        // The layers beside the stack: (number, name, more words).
        let mut beside: Vec<(u32, String, Props)> = Vec::new();
        let copper = || p("COPTHICK", "1.378mil");
        for (id, name) in system() {
            beside.push((id, name.into(), Vec::new()));
        }
        for k in 1..=30 {
            if !has(MID + k) {
                let more = vec![copper(), p("COMPONENTPLACEMENT", "0")];
                beside.push((MID + k, format!("Mid-Layer {k}"), more));
            }
        }
        for k in 1..=16 {
            if !has(PLANE + k) {
                let more = vec![copper(), p("PULLBACKDISTANCE", "20mil")];
                beside.push((PLANE + k, format!("Internal Plane {k}"), more));
            }
        }
        beside.push((SYSTEM + 12, "Drill Guide".into(), Vec::new()));
        beside.push((SYSTEM + 13, "Keep-Out Layer".into(), Vec::new()));
        beside.push((SYSTEM + 14, "Drill Drawing".into(), Vec::new()));
        for k in 1..=32u32 {
            let on = self.mech.iter().any(|&m| u32::from(m) == k);
            let on = p("MECHENABLED", if on { "TRUE" } else { "FALSE" });
            beside.push((MECH + k, format!("Mechanical {k}"), vec![on]));
        }
        let beside: Vec<(u32, Props)> = beside
            .into_iter()
            .map(|(id, name, more)| {
                let mut w = vec![
                    p("ID", (self.guid)()),
                    p("NAME", name),
                    p("LAYERID", id.to_string()),
                    p("USEDBYPRIMS", "FALSE"),
                ];
                w.extend(more);
                (id, w)
            })
            .collect();

        let mut out = Vec::new();
        let first = system().len();
        let words = |l: &Props| l.clone();
        let own = stack
            .iter()
            .map(|l| l.iter().map(|&(k, v)| p(k, v)).collect::<Props>());
        let cache = beside[..first]
            .iter()
            .map(|l| words(&l.1))
            .chain(own.clone())
            .chain(beside[first..].iter().map(|l| words(&l.1)));
        for (n, l) in cache.enumerate() {
            out.extend(
                l.iter()
                    .map(|(k, v)| (format!("V9_CACHE_LAYER{n}_{k}"), v.clone())),
            );
        }
        // Master and board stacks once more, under their older names.
        for (k, v) in master {
            let k = if let Some(k) = k.strip_prefix("V9_MASTERSTACK_") {
                format!("LAYERMASTERSTACK_V8{k}")
            } else if let Some(k) = k.strip_prefix("V9_SUBSTACK") {
                format!("LAYERSUBSTACK_V8_{}", k.replacen('_', "", 1))
            } else {
                continue;
            };
            out.push((k, v.clone()));
        }
        let copper = |id: u32| (MID..=PLANE + 16).contains(&id);
        let v8 = own.chain(beside.iter().filter(|l| !copper(l.0)).map(|l| words(&l.1)));
        for (n, l) in v8.enumerate() {
            for (k, v) in l {
                let bar = if k.starts_with('{') { "_" } else { "" };
                out.push((format!("LAYER_V8_{n}{bar}{k}"), v));
            }
        }
        out
    }
}

/// A layer of the oldest, numbered form.
pub(crate) struct Numbered {
    pub name: String,
    pub prev: u8,
    pub next: u8,
    pub copper: String,
    pub diel: [String; 4],
}

/// All 82 layers of the oldest form, five to a section, then Altium's
/// mechanical layers over 16. `own` gives those of the stack.
pub(crate) fn numbered(
    out: &mut Props,
    own: &std::collections::BTreeMap<u8, Numbered>,
    mech: &[u8],
) {
    let plain = |copper: &str, id: &str, none: &str, on: bool, name: String| {
        let on = if on { "TRUE" } else { "FALSE" };
        [
            ("NAME", name.as_str()),
            ("PREV", none),
            ("NEXT", none),
            ("MECHENABLED", on),
            ("COPTHICK", copper),
            ("DIELTYPE", "0"),
            ("DIELCONST", "4.800"),
            ("DIELHEIGHT", "12.6mil"),
            ("DIELMATERIAL", "FR-4"),
        ]
        .map(|(k, v)| p(&format!("{id}{k}"), v))
    };
    for id in 1..=82u8 {
        if id > 1 && id % 5 == 1 {
            section(out);
        }
        let key = format!("LAYER{id}");
        if let Some(l) = own.get(&id) {
            let [kind, k, h, m] = &l.diel;
            out.extend(
                [
                    ("NAME", l.name.as_str()),
                    ("PREV", &l.prev.to_string()),
                    ("NEXT", &l.next.to_string()),
                    ("MECHENABLED", "FALSE"),
                    ("COPTHICK", &l.copper),
                    ("DIELTYPE", kind),
                    ("DIELCONST", k),
                    ("DIELHEIGHT", h),
                    ("DIELMATERIAL", m),
                ]
                .map(|(k, v)| p(&format!("{key}{k}"), v)),
            );
            continue;
        }
        let name = match id {
            1 => "Top Layer".into(),
            2..=31 => format!("Mid-Layer {}", id - 1),
            32 => "Bottom Layer".into(),
            39..=54 => format!("Internal Plane {}", id - 38),
            57..=72 => format!("Mechanical {}", id - 56),
            33 => "Top Overlay".into(),
            34 => "Bottom Overlay".into(),
            35 => "Top Paste".into(),
            36 => "Bottom Paste".into(),
            37 => "Top Solder".into(),
            38 => "Bottom Solder".into(),
            55 => "Drill Guide".into(),
            56 => "Keep-Out Layer".into(),
            73 => "Drill Drawing".into(),
            74 => "Multi-Layer".into(),
            75 => "Connections".into(),
            76 => "Background".into(),
            77 => "DRC Error Markers".into(),
            78 => "Selections".into(),
            79 => "Visible Grid 1".into(),
            80 => "Visible Grid 2".into(),
            81 => "Pad Holes".into(),
            _ => "Via Holes".to_string(),
        };
        let on = (57..=72).contains(&id) && mech.contains(&(id - 56));
        let cu = if id <= 54 { "1.378mil" } else { "1.4mil" };
        out.extend(plain(cu, &key, "0", on, name));
    }
    for k in 17..=32u32 {
        let key = format!("LAYERV7_{}", k - 17);
        out.push(p(&format!("{key}LAYERID"), (MECH + k).to_string()));
        let none = SYSTEM.to_string();
        out.extend(plain(
            "1.4mil",
            &key,
            &none,
            false,
            format!("Mechanical {k}"),
        ));
    }
}

/// How the 3D view looks: body, prepreg, parts and their models all shown,
/// the laminate in its own colour and nearly opaque, so that the board's
/// thickness and steps are seen.
pub(crate) fn view3d(out: &mut Props, laminate: [u8; 3]) {
    let bgr =
        |[r, g, b]: [u8; 3]| (u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16).to_string();
    let body = bgr(laminate);
    let mask = bgr([36, 120, 50]);
    let ink = bgr([250, 250, 250]);
    let words: [(&str, &str); 42] = [
        ("RECORD", "Board"),
        ("CFGALL.CONFIGURATIONKIND", "3"),
        ("CFGALL.CONFIGURATIONDESC", "Trace"),
        ("CFGALL.COMPONENTBODYREFPOINTCOLOR", "16777215"),
        ("CFGALL.COMPONENTBODYSNAPPOINTCOLOR", "16777215"),
        ("CFGALL.SHOWCOMPONENTSNAPMARKERS", "FALSE"),
        ("CFGALL.SHOWCOMPONENTSNAPREFERENCE", "FALSE"),
        ("CFGALL.SHOWCOMPONENTSNAPCUSTOM", "FALSE"),
        ("CFG3D.POSITIVETOPSOLDERMASK", "TRUE"),
        ("CFG3D.POSITIVEBOTTOMSOLDERMASK", "TRUE"),
        ("CFG3D.SHOWCOMPONENTBODIES", "TRUE"),
        ("CFG3D.SHOWCOMPONENTSTEPMODELS", "TRUE"),
        ("CFG3D.COMPONENTMODELPREFERENCE", "0"),
        ("CFG3D.SHOWCOMPONENTAXES", "FALSE"),
        ("CFG3D.SHOWBOARDCORE", "TRUE"),
        ("CFG3D.SHOWBOARDPREPREG", "TRUE"),
        ("CFG3D.SHOWTOPSILKSCREEN", "TRUE"),
        ("CFG3D.SHOWBOTSILKSCREEN", "TRUE"),
        ("CFG3D.SHOWORIGINMARKER", "TRUE"),
        ("CFG3D.EYEDIST", "2000"),
        ("CFG3D.SHOWCUTOUTS", "TRUE"),
        ("CFG3D.SHOWROUTETOOLPATH", "TRUE"),
        ("CFG3D.SHOWROOMS3D", "FALSE"),
        ("CFG3D.USESYSCOLORSFOR3D", "FALSE"),
        ("CFG3D.WORKSPACECOLOR", "16777215"),
        ("CFG3D.BOARDCORECOLOR", &body),
        ("CFG3D.BOARDPREPREGCOLOR", &body),
        ("CFG3D.TOPSOLDERMASKCOLOR", &mask),
        ("CFG3D.BOTSOLDERMASKCOLOR", &mask),
        ("CFG3D.COPPERCOLOR", "2402753"),
        ("CFG3D.TOPSILKSCREENCOLOR", &ink),
        ("CFG3D.BOTSILKSCREENCOLOR", &ink),
        ("CFG3D.BOARDCORECOLOROPACITY", "0.900000"),
        ("CFG3D.BOARDPREPREGCOLOROPACITY", "0.900000"),
        ("CFG3D.TOPSOLDERMASKCOLOROPACITY", "0.800000"),
        ("CFG3D.BOTSOLDERMASKCOLOROPACITY", "0.800000"),
        ("CFG3D.COPPERCOLOROPACITY", "1.000000"),
        ("CFG3D.TOPSILKSCREENCOLOROPACITY", "1.000000"),
        ("CFG3D.BOTSILKSCREENCOLOROPACITY", "1.000000"),
        ("CFG3D.BOARDTHICKNESSSCALING", "1.000000"),
        ("CFG3D.SHOWMECHANICALLAYERS", "FALSE"),
        ("CFG3D.MECHANICALLAYERSOPACITY", "1.000000"),
    ];
    let text: String = words.iter().map(|(k, v)| format!("`{k}={v}")).collect();
    section(out);
    out.push(p("CURRENT2D3DVIEWSTATE", "2D"));
    section(out);
    out.push(p("3DCONFIGTYPE", ".config_3d"));
    out.push(p("3DCONFIGURATION", text));
    section(out);
    out.push(p("3DCONFIGFULLFILENAME", "(Not Saved)"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_models_checksum_is_altiums() {
        // 73 once, 83 once, 79 twice.
        assert_eq!(super::checksum(b"ISO"), 73 + 83 + 158);
        assert_eq!(super::checksum(b""), 0);
    }
}
