//! Part temperatures and ratings from a SPICE run's losses: each part's
//! rise is its average loss times its thermal resistance, junction (or
//! hot spot) to ambient. The resistance is the one given (`D1=60` K/W)
//! or, failing that, a typical figure for the part's footprint on a
//! JEDEC test board with little copper; real boards with planes and
//! pours run cooler, so these are a first look, not a thermal model.
//! Chip resistors are also checked against their size's power rating.

/// A typical junction-to-ambient thermal resistance (K/W) for a
/// footprint name, and the package it was read as. Diodes and
/// transistors only: passives are rated by power instead.
pub fn typical_rth(footprint: &str) -> Option<(f64, &'static str)> {
    let f: String = footprint
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    // Longest names first: SOD123F before SOD123, SOT223 before SOT23.
    const TABLE: &[(&str, f64, &str)] = &[
        ("POWERPAK1212", 60.0, "PowerPAK 1212-8"),
        ("POWERPAKSO8", 50.0, "PowerPAK SO-8"),
        ("DFN5X6", 50.0, "DFN 5x6"),
        ("DFN3X3", 60.0, "DFN 3x3"),
        ("SO8FL", 50.0, "SO-8FL"),
        ("LFPAK", 50.0, "LFPAK"),
        ("D2PAK", 40.0, "D2PAK"),
        ("TO263", 40.0, "D2PAK"),
        ("DPAK", 50.0, "DPAK"),
        ("TO252", 50.0, "DPAK"),
        ("TO247", 40.0, "TO-247"),
        ("TO220", 62.0, "TO-220"),
        ("SOT223", 60.0, "SOT-223"),
        ("SOT89", 125.0, "SOT-89"),
        ("SOT363", 400.0, "SOT-363"),
        ("SOT323", 450.0, "SOT-323"),
        ("SC70", 450.0, "SC-70"),
        ("SOT236", 200.0, "SOT-23-6"),
        ("SOT23", 300.0, "SOT-23"),
        ("SOD123F", 180.0, "SOD-123F"),
        ("SOD123", 250.0, "SOD-123"),
        ("SOD323", 450.0, "SOD-323"),
        ("SOD523", 600.0, "SOD-523"),
        ("POWERDI123", 150.0, "PowerDI-123"),
        ("DO214AC", 100.0, "SMA"),
        ("DO214AA", 75.0, "SMB"),
        ("DO214AB", 55.0, "SMC"),
        ("SMA", 100.0, "SMA"),
        ("SMB", 75.0, "SMB"),
        ("SMC", 55.0, "SMC"),
        ("SOIC8", 80.0, "SO-8"),
        ("SO8", 80.0, "SO-8"),
        ("QFN", 40.0, "QFN"),
    ];
    TABLE
        .iter()
        .find(|(k, _, _)| f.contains(k))
        .map(|(_, r, n)| (*r, *n))
}

/// A chip resistor's rated power (W) by its size code in the footprint
/// name (0402 = 1/16 W ... 2512 = 1 W), and the size.
pub fn chip_rating(footprint: &str) -> Option<(f64, &'static str)> {
    let f = footprint.to_ascii_uppercase();
    const TABLE: &[(&str, f64)] = &[
        ("2512", 1.0),
        ("2010", 0.75),
        ("1218", 1.0),
        ("1210", 0.5),
        ("1206", 0.25),
        ("0805", 0.125),
        ("0603", 0.1),
        ("0402", 0.0625),
        ("0201", 0.05),
    ];
    // Metric names: 1608 is 0603, 1005 is 0402.
    const METRIC: &[(&str, &str)] = &[
        ("6332", "2512"),
        ("5025", "2010"),
        ("3225", "1210"),
        ("3216", "1206"),
        ("2012", "0805"),
        ("1608", "0603"),
        ("1005", "0402"),
        ("0603M", "0201"),
    ];
    for (k, w) in TABLE {
        if f.contains(k) {
            return Some((*w, k));
        }
    }
    for (m, k) in METRIC {
        if f.contains(m) {
            let w = TABLE.iter().find(|(n, _)| n == k).map(|x| x.1)?;
            return Some((w, k));
        }
    }
    None
}

/// Thermal resistances typed one group a line, `D1 Q1=60` (K/W).
pub fn parse_rth(text: &str) -> Result<Vec<(String, f64)>, String> {
    let mut out: Vec<(String, f64)> = Vec::new();
    for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (parts, v) = l
            .split_once('=')
            .ok_or(format!("{l:?}: write PARTS=K/W (D1 Q1=60)"))?;
        let v = v
            .trim()
            .trim_end_matches("K/W")
            .trim_end_matches("C/W")
            .trim();
        let v: f64 = v
            .parse()
            .map_err(|_| format!("{l:?}: {v:?} is not a thermal resistance"))?;
        if v <= 0.0 {
            return Err(format!("{l:?}: the thermal resistance must be above 0"));
        }
        for p in parts.split([' ', ',', ';']).filter(|p| !p.is_empty()) {
            out.retain(|x| !x.0.eq_ignore_ascii_case(p));
            out.push((p.to_string(), v));
        }
    }
    Ok(out)
}

/// One part's thermal result.
#[derive(Clone, Debug, PartialEq)]
pub struct Heat {
    pub part: String,
    pub loss: f64,
    /// K/W, and where it came from ("given" or the package).
    pub rth: f64,
    pub from: String,
    pub temp: f64,
}

/// One resistor's power against its rating.
#[derive(Clone, Debug, PartialEq)]
pub struct Rating {
    pub part: String,
    pub loss: f64,
    pub rated: f64,
    pub size: String,
}

/// Temperatures of the parts with a thermal resistance (given, or typical
/// for a diode's or transistor's footprint), hottest first, and chip
/// resistors' power against their rating, worst first. `lost` is each
/// part's average loss (W), `footprint` a part's footprint name.
pub fn assess(
    lost: &[(String, f64)],
    footprint: impl Fn(&str) -> Option<String>,
    rth: &[(String, f64)],
    ambient: f64,
) -> (Vec<Heat>, Vec<Rating>) {
    let mut heat = Vec::new();
    let mut ratings = Vec::new();
    for (p, w) in lost {
        let w = w.max(0.0);
        let fp = footprint(p).unwrap_or_default();
        let kind = p.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
        let given = rth.iter().find(|(x, _)| x.eq_ignore_ascii_case(p));
        let r = match given {
            Some((_, r)) => Some((*r, "given".to_string())),
            None if kind.starts_with(['D', 'Q', 'M', 'U']) => {
                typical_rth(&fp).map(|(r, n)| (r, format!("typical {n}")))
            }
            None => None,
        };
        if let Some((r, from)) = r {
            heat.push(Heat {
                part: p.clone(),
                loss: w,
                rth: r,
                from,
                temp: ambient + w * r,
            });
        }
        if kind.starts_with('R') && !kind.starts_with("RV") {
            if let Some((rated, size)) = chip_rating(&fp) {
                ratings.push(Rating {
                    part: p.clone(),
                    loss: w,
                    rated,
                    size: size.to_string(),
                });
            }
        }
    }
    heat.sort_by(|a, b| b.temp.total_cmp(&a.temp));
    ratings.sort_by(|a, b| (b.loss / b.rated).total_cmp(&(a.loss / a.rated)));
    (heat, ratings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_and_temperatures() {
        assert_eq!(typical_rth("SOD-123F").unwrap().1, "SOD-123F");
        assert_eq!(typical_rth("SOD123").unwrap().0, 250.0);
        assert_eq!(typical_rth("SOT-223-3").unwrap().1, "SOT-223");
        assert_eq!(typical_rth("DIOM5226X230N (DO-214AC)").unwrap().1, "SMA");
        assert_eq!(chip_rating("RESC1608X55N").unwrap().1, "0603");
        assert_eq!(chip_rating("R_2512").unwrap().0, 1.0);
        assert_eq!(
            parse_rth("D1 Q1=60\nL1 = 40 K/W").unwrap(),
            vec![
                ("D1".into(), 60.0),
                ("Q1".into(), 60.0),
                ("L1".into(), 40.0)
            ]
        );
        let lost = vec![
            ("D1".to_string(), 0.25),
            ("L1".to_string(), 0.03),
            ("R7".to_string(), 0.08),
            ("C1".to_string(), 0.004),
        ];
        let fp = |p: &str| {
            Some(
                match p {
                    "D1" => "SMA",
                    "R7" => "0603",
                    _ => "",
                }
                .to_string(),
            )
        };
        let (h, r) = assess(&lost, fp, &[("L1".into(), 40.0)], 25.0);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].part, "D1");
        assert!((h[0].temp - 50.0).abs() < 1e-9);
        assert_eq!(h[0].from, "typical SMA");
        assert!((h[1].temp - 26.2).abs() < 1e-9);
        assert_eq!(r.len(), 1);
        assert!((r[0].loss / r[0].rated - 0.8).abs() < 1e-9);
    }
}
