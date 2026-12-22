//! Stack-up files: a board's layers as text, for boards whose file carries
//! no cross-section (or a wrong one).
//!
//! One layer per line, top first, fields split by commas, tabs or `;`:
//!
//! ```text
//! # name, kind, thickness, Er, Df
//! Mask,    mask,       0.4mil, 3.5
//! L1,      copper,     2.15mil, rough=0.3um, etch=2.5
//! Rogers,  dielectric, 8mil,  3.55, 0.0027, RO4003C, at=10GHz
//! L2,      copper,     0.6mil
//! core,    dielectric, 4mil,  3.6,  0.0035
//! ```
//!
//! `kind` is copper (also conductor, plane, signal), dielectric (also
//! core, prepreg, laminate) or mask (solder mask). Thickness takes mil, mm, um, in or oz (copper); a bare
//! number is mil. Er and Df may be left out; copper may end with a
//! material name. After the thickness, `at=` gives the frequency Er and Df
//! hold at (they then follow the wideband model), `rough=` a copper's RMS
//! roughness and `etch=` its etch factor. Blank lines and lines from `#` are skipped.

use crate::{LayerKind, Length, StackLayer, Stackup};

pub fn parse(text: &str) -> Result<Stackup, String> {
    let mut st = Stackup::default();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let err = |m: &str| format!("line {}: {m}: {line}", n + 1);
        // An empty field between commas holds its place (no Er, but a
        // material); a run of tabs only lines columns up.
        let mut f: Vec<&str> = Vec::new();
        let (mut spec_ghz, mut roughness_um, mut etch_factor) = (None, None, None);
        for part in line.split([',', ';']) {
            let mut any = false;
            for x in part.split('\t').map(str::trim).filter(|x| !x.is_empty()) {
                any = true;
                let opt = x.split_once('=').map(|(k, v)| (k.trim(), v.trim()));
                match opt {
                    Some((k, v)) if f.len() >= 3 => {
                        let (to, unit) = match k.to_ascii_lowercase().as_str() {
                            "at" => (&mut spec_ghz, "ghz"),
                            "rough" => (&mut roughness_um, "um"),
                            "etch" => (&mut etch_factor, ""),
                            _ => return Err(err(&format!("unknown setting {k}"))),
                        };
                        let v = v.to_ascii_lowercase();
                        let x = v.strip_suffix(unit).unwrap_or(&v).trim().parse::<f64>();
                        match x {
                            Ok(x) if x.is_finite() && x > 0.0 => *to = Some(x),
                            _ => return Err(err(&format!("{k} needs a number above 0"))),
                        }
                    }
                    _ => f.push(x),
                }
            }
            if !any {
                f.push("");
            }
        }
        if f.len() < 3 {
            return Err(err("needs name, kind and thickness"));
        }
        let kind = match f[1].to_ascii_lowercase().as_str() {
            "copper" | "conductor" | "plane" | "signal" | "cu" => LayerKind::Copper,
            "dielectric" | "core" | "prepreg" | "laminate" => LayerKind::Dielectric,
            "mask" | "soldermask" | "solder mask" => LayerKind::SolderMask,
            k => return Err(err(&format!("unknown kind {k}"))),
        };
        let thickness = thickness(f[2]).ok_or_else(|| err("not a thickness"))?;
        let num = |i: usize| f.get(i).and_then(|v| v.parse::<f64>().ok());
        let (er, df) = match kind {
            LayerKind::Copper => (None, None),
            _ => (num(3), num(4)),
        };
        if let Some(e) = er {
            if !(1.0..=20.0).contains(&e) {
                return Err(err("Er out of range"));
            }
        }
        if let Some(d) = df {
            if !(0.0..1.0).contains(&d) {
                return Err(err("Df out of range"));
            }
        }
        let material = match kind {
            LayerKind::Copper => f.get(3),
            _ => f.get(5),
        }
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
        st.layers.push(StackLayer {
            name: f[0].to_string(),
            altium_id: None,
            kind,
            thickness,
            dielectric_constant: er,
            loss_tangent: df,
            roughness_um,
            material,
            spec_ghz,
            etch_factor,
        });
    }
    if !st.layers.iter().any(|l| l.kind == LayerKind::Copper) {
        return Err("no copper layers".into());
    }
    Ok(st)
}

fn thickness(v: &str) -> Option<Length> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(oz) = v.strip_suffix("oz") {
        return oz
            .trim()
            .parse::<f64>()
            .ok()
            .map(|x| Length::from_mil(x * 1.37));
    }
    Length::parse(&v.replace(' ', ""))
}

/// Puts `file`'s stack-up on `board`. With as many copper layers as the
/// board, the board keeps its own copper names; otherwise it is refused.
/// A file that names no solder mask leaves the board's as it is.
pub fn apply(board: &mut crate::Board, file: &Stackup) -> Result<(), String> {
    apply_to(&mut board.stackup, file)
}

/// As `apply`, on a stack-up.
pub fn apply_to(current: &mut Stackup, file: &Stackup) -> Result<(), String> {
    let have: Vec<String> = current
        .layers
        .iter()
        .filter(|l| l.kind == LayerKind::Copper)
        .map(|l| l.name.clone())
        .collect();
    let n = file
        .layers
        .iter()
        .filter(|l| l.kind == LayerKind::Copper)
        .count();
    if !have.is_empty() && have.len() != n {
        return Err(format!(
            "the stack-up has {n} copper layers, the board {}",
            have.len()
        ));
    }
    let mut st = file.clone();
    let mut names = have.into_iter();
    for l in st.layers.iter_mut() {
        if l.kind == LayerKind::Copper {
            if let Some(name) = names.next() {
                l.name = name;
            }
        }
    }
    let mask = |l: &StackLayer| l.kind == LayerKind::SolderMask;
    if !st.layers.iter().any(mask) {
        let cu = |l: &StackLayer| l.kind == LayerKind::Copper;
        let first = current.layers.iter().position(cu).unwrap_or(0);
        let (top, rest) = current.layers.split_at(first);
        let top: Vec<_> = top.iter().filter(|l| mask(l)).cloned().collect();
        let bottom: Vec<_> = rest.iter().filter(|l| mask(l)).cloned().collect();
        st.layers.splice(0..0, top);
        st.layers.extend(bottom);
    }
    *current = st;
    Ok(())
}

/// The board's stack-up as a stack-up file.
pub fn write(st: &Stackup) -> String {
    // What splits fields, or starts a comment, can't be in a name.
    let plain = |s: &str| s.replace([',', ';', '\t', '#', '=', '\n'], " ");
    let num = |v: Option<f64>| v.map_or(String::new(), |x| x.to_string());
    let mut o = String::from(
        "# name, kind, thickness, Er, Df, material, at=GHz Er and Df hold at\n\
         # copper: name, copper, thickness, material, rough=um, etch=factor\n",
    );
    for l in &st.layers {
        let kind = match l.kind {
            LayerKind::Copper => "copper",
            LayerKind::Dielectric => "dielectric",
            LayerKind::SolderMask => "mask",
            _ => continue,
        };
        // To the nanometre, as the board keeps it.
        let mut f = vec![
            plain(&l.name),
            kind.to_string(),
            format!("{:.5}mil", l.thickness.mil()),
        ];
        if l.kind != LayerKind::Copper {
            f.push(num(l.dielectric_constant));
            f.push(num(l.loss_tangent));
        }
        f.push(l.material.as_deref().map_or(String::new(), plain));
        while f.last().is_some_and(|x| x.trim().is_empty()) {
            f.pop();
        }
        for (k, v, unit) in [
            ("at", l.spec_ghz, "GHz"),
            ("rough", l.roughness_um, "um"),
            ("etch", l.etch_factor, ""),
        ] {
            if let Some(v) = v {
                f.push(format!("{k}={v}{unit}"));
            }
        }
        o += &f.join(", ");
        o.push('\n');
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_writes_and_applies() {
        let st = parse(
            "# test\nTop, copper, 1oz\nRogers; dielectric; 8mil; 3.55; 0.0027\n\
             L2\tplane\t0.6\ncore, core, 0.1mm, 3.6\nBot, copper, 35um\n",
        )
        .unwrap();
        assert_eq!(st.layers.len(), 5);
        assert!((st.layers[0].thickness.mil() - 1.37).abs() < 1e-6);
        assert_eq!(st.layers[1].dielectric_constant, Some(3.55));
        assert_eq!(st.layers[1].loss_tangent, Some(0.0027));
        assert!((st.layers[3].thickness.mil() - 3.937).abs() < 1e-3);
        assert!((st.layers[4].thickness.mil() - 1.378).abs() < 1e-3);
        let again = parse(&write(&st)).unwrap();
        assert_eq!(again.layers.len(), 5);
        assert_eq!(again.layers[1].dielectric_constant, Some(3.55));
        // Everything a layer holds comes back.
        let full = parse(
            "Mask, mask, 0.4mil, 3.5, 0.02\nTop, copper, 1.41mil, RA, rough=0.3um, etch=2.5\n\
             Core, core, 4.123mil, 3.55, 0.0027, RO4003C, at=10GHz\n\
             Pp, prepreg, 3mil, , , FR4\nBot, copper, 1oz, etch=3\nMask2, mask, 0.4mil\n",
        )
        .unwrap();
        assert_eq!(full.layers[0].kind, LayerKind::SolderMask);
        assert_eq!(full.layers[1].roughness_um, Some(0.3));
        assert_eq!(full.layers[1].material.as_deref(), Some("RA"));
        assert_eq!(full.layers[2].spec_ghz, Some(10.0));
        assert_eq!(full.layers[3].dielectric_constant, None);
        assert_eq!(full.layers[3].material.as_deref(), Some("FR4"));
        let back = parse(&write(&full)).unwrap();
        assert_eq!(format!("{back:?}"), format!("{full:?}"));
        for bad in ["etch=0", "at=x", "speed=3"] {
            assert!(parse(&format!("a, copper, 1mil, {bad}")).is_err());
        }
        // A file without mask lines keeps the board's.
        let mut kept = full.clone();
        apply_to(&mut kept, &parse("a,cu,1\nb,core,4\nc,cu,1").unwrap()).unwrap();
        let kinds: Vec<_> = kept.layers.iter().map(|l| l.kind).collect();
        assert_eq!(kinds[0], LayerKind::SolderMask);
        assert_eq!(kinds[4], LayerKind::SolderMask);
        assert_eq!(kinds.len(), 5);
        let mut b = crate::Board::default();
        for n in ["TOP", "L2", "BOTTOM"] {
            b.stackup.layers.push(StackLayer {
                name: n.into(),
                altium_id: None,
                kind: LayerKind::Copper,
                thickness: Length(0),
                dielectric_constant: None,
                loss_tangent: None,
                roughness_um: None,
                material: None,
                spec_ghz: None,
                etch_factor: None,
            });
        }
        apply(&mut b, &st).unwrap();
        assert_eq!(b.stackup.layers[2].name, "L2");
        assert_eq!(b.stackup.layers[4].name, "BOTTOM");
        assert!(parse("a, copper, x").is_err());
        let mut two = crate::Board::default();
        two.stackup.layers = b.stackup.layers[..1].to_vec();
        assert!(apply(&mut two, &st).is_err());
    }
}
