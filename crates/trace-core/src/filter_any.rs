//! Any kind of filter behind one door: what to ask for, what came out, its
//! dimensions, drawing, response, and its 3D model.

use crate::filter::{Band, Shape};
use crate::filter_coax::{Block, CoaxFilter};
use crate::filter_copper::{size, Kind, Printed, Rect, Solve, Spec};
use crate::filter_helix::Helix;
use crate::filter_iris::{IrisFilter, IrisSpec};
use crate::filter_ladder::{l_match, lc, si, Crystal, CrystalFilter, Ladder, Pass};
use crate::filter_line::{Sub, COPPER, GOLD};
use crate::filter_ltcc::{Ltcc, Tape};
use crate::filter_rods::Cavity;
use crate::filter_siw::{SiwFilter, SiwSolve, SiwSpec};
use crate::filter_sss::{self, Channel, Suspended};
use faer::c64;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Printed(Kind),
    /// The same strips of gold on polished alumina, much finer.
    Film(Kind),
    /// Strips on a thin board held in air: high-pass and low-pass in a row.
    Suspended,
    /// Coils and plates inside a fired chip.
    Ltcc,
    /// Quarter-wave blocks of dense ceramic.
    Ceramic,
    /// Cavities in the board itself, between vias.
    Siw,
    /// Rods in a metal box: interdigital or combline.
    Cavity(Kind),
    /// Cavities in rectangular waveguide between irises.
    Waveguide,
    Helical,
    Crystal,
    Lc(Pass),
}

impl Family {
    /// Every kind, with the word the command line knows it by.
    pub fn all() -> Vec<(&'static str, Family)> {
        vec![
            ("edge", Family::Printed(Kind::EdgeCoupled)),
            ("hairpin", Family::Printed(Kind::Hairpin)),
            ("interdigital", Family::Printed(Kind::Interdigital)),
            ("combline", Family::Printed(Kind::Combline)),
            ("stepped", Family::Printed(Kind::Stepped)),
            ("stubs", Family::Printed(Kind::OpenStub)),
            ("film-interdigital", Family::Film(Kind::Interdigital)),
            ("film-hairpin", Family::Film(Kind::Hairpin)),
            ("film-edge", Family::Film(Kind::EdgeCoupled)),
            ("suspended", Family::Suspended),
            ("ltcc", Family::Ltcc),
            ("ceramic", Family::Ceramic),
            ("siw", Family::Siw),
            ("cavity-combline", Family::Cavity(Kind::Combline)),
            ("cavity-interdigital", Family::Cavity(Kind::Interdigital)),
            ("waveguide", Family::Waveguide),
            ("helical", Family::Helical),
            ("crystal", Family::Crystal),
            ("lc-low", Family::Lc(Pass::Low)),
            ("lc-high", Family::Lc(Pass::High)),
            ("lc-band", Family::Lc(Pass::Band)),
            ("lc-stop", Family::Lc(Pass::Stop)),
        ]
    }

    pub fn label(self) -> String {
        match self {
            Family::Printed(k) => k.label().into(),
            Family::Film(k) => format!("{}, thin film", k.label()),
            Family::Suspended => "Suspended substrate".into(),
            Family::Ltcc => "LTCC chip".into(),
            Family::Ceramic => "Ceramic resonators".into(),
            Family::Cavity(k) => format!("{} cavity", k.label()),
            Family::Siw => "SIW (guide of vias)".into(),
            Family::Waveguide => "Waveguide, irises".into(),
            Family::Helical => "Helical resonators".into(),
            Family::Crystal => "Crystal ladder".into(),
            Family::Lc(p) => format!("LC {}", p.label().to_lowercase()),
        }
    }

    /// Has it a lower band edge? (Else only the upper one counts.)
    pub fn low_pass(self) -> bool {
        match self {
            Family::Printed(k) => k.low_pass(),
            Family::Lc(p) => p == Pass::Low,
            _ => false,
        }
    }
}

/// What to design.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ask {
    pub family: Family,
    pub band: Band,
    pub z0: f64,
    /// Printed kinds.
    pub sub: Sub,
    pub zr: f64,
    pub z_hi: f64,
    pub z_lo: f64,
    pub via: f64,
    /// The conductors' roughness, RMS, µm (0 smooth), whatever the kind.
    pub rough: f64,
    /// SIW: between the rows of vias, and from via to via, mm; 0 chooses.
    pub siw: [f64; 2],
    /// The box of a cavity filter; None sizes it for the band.
    pub cavity: Option<Cavity>,
    /// Waveguide width, height and iris thickness, mm; None the standard
    /// one for the band.
    pub guide: Option<[f64; 3]>,
    /// A helical filter's can, mm; 0 chooses.
    pub side: f64,
    /// The crystals, and the bandwidth in Hz (their own frequency sets the
    /// band).
    pub crystal: Crystal,
    pub width_hz: f64,
    /// An LC ladder that starts with its inductor.
    pub coil: bool,
    /// Suspended: the low-pass's order (`band.order` is the high-pass's),
    /// the housing inside (width, 0 to choose, and height) and the narrow
    /// strips, mm. The board is `sub`.
    pub low: usize,
    pub housing: [f64; 2],
    pub thin: f64,
    /// LTCC: notches under and over the band, GHz (0: none), and the room
    /// for each part, mm. The tape is `sub`, `h` between plates.
    pub notch: [f64; 2],
    pub room: [f64; 2],
}

impl Ask {
    pub fn new(family: Family) -> Ask {
        let (lo, hi) = match family {
            Family::Printed(k) if k.low_pass() => (0.0, 4.0),
            Family::Printed(_) => (3.8, 4.2),
            Family::Film(_) => (3.0, 3.6),
            Family::Suspended => (1.8, 4.2),
            Family::Ltcc => (0.9, 2.35),
            Family::Ceramic => (0.645, 0.695),
            Family::Cavity(_) => (1.71, 1.79),
            Family::Siw => (9.7, 10.3),
            Family::Waveguide => (9.85, 10.15),
            Family::Helical => (0.144, 0.148),
            Family::Crystal => (0.0, 0.0),
            Family::Lc(_) => (0.09, 0.11),
        };
        Ask {
            family,
            band: Band {
                shape: Shape::Chebyshev(0.1),
                order: match family {
                    Family::Crystal => 6,
                    Family::Film(_) | Family::Ltcc | Family::Ceramic => 5,
                    Family::Suspended => 13,
                    _ => 3,
                },
                lo,
                hi,
            },
            z0: 50.0,
            sub: Sub {
                strip: false,
                er: 3.66,
                tand: 0.0037,
                h: 0.508,
                t: 0.035,
                rough: 0.0,
                sigma: crate::filter_line::COPPER,
            },
            rough: 0.0,
            zr: if matches!(
                family,
                Family::Printed(Kind::Hairpin) | Family::Film(Kind::Hairpin)
            ) {
                60.0
            } else {
                50.0
            },
            z_hi: 100.0,
            z_lo: 22.0,
            via: if family == Family::Siw { 0.5 } else { 0.4 },
            siw: [0.0; 2],
            cavity: None,
            guide: None,
            side: 0.0,
            crystal: Crystal {
                fs: 8.9985e6,
                lm: 14e-3,
                rm: 10.0,
                c0: 3.5e-12,
            },
            width_hz: 2400.0,
            coil: false,
            low: 11,
            housing: [0.0, 3.0],
            thin: 0.2,
            notch: [0.0; 2],
            room: Tape::default().room,
        }
        .own_board()
    }
}

impl Ask {
    /// With the material its kind is made on.
    pub fn own_board(mut self) -> Ask {
        let s = &mut self.sub;
        (s.er, s.tand, s.h, s.t, s.sigma) = match self.family {
            Family::Film(_) => (9.9, 2e-4, 0.635, 0.005, GOLD),
            Family::Suspended => (2.2, 9e-4, 0.127, filter_sss::THICK, COPPER),
            Family::Ltcc => (7.8, 0.003, 0.025, 0.01, COPPER),
            _ => (3.66, 0.0037, 0.508, 0.035, COPPER),
        };
        s.strip = false;
        if matches!(self.family, Family::Film(_)) {
            self.via = 0.25;
        }
        self
    }

    /// Is the laminate the same sort for this kind as for `f`?
    pub fn same_board(&self, f: Family) -> bool {
        let sort = |f: Family| match f {
            Family::Film(_) => 1,
            Family::Suspended => 2,
            Family::Ltcc => 3,
            _ => 0,
        };
        sort(self.family) == sort(f)
    }
}

/// A filter that was designed.
#[derive(Clone, Debug)]
pub enum Made {
    Printed(Box<Printed>),
    Siw(Box<SiwFilter>),
    Waveguide(IrisFilter),
    Helical(Helix),
    Crystal(CrystalFilter),
    Lc(Pass, Band, Ladder),
    Suspended(Box<Suspended>),
    Ltcc(Box<Ltcc>),
    Ceramic(CoaxFilter),
}

/// A word of care when a 3D solve's mesh was still changing the answer.
pub fn unsettled(sol: &crate::fem3d::Solution) -> Option<String> {
    if sol.missed > 0 {
        return Some(format!(
            "{} posts were too small for the mesh and are missing from this solve: allow more unknowns.",
            sol.missed
        ));
    }
    // A last small refinement moves little and shows nothing: look at all
    // that made the mesh a quarter larger.
    let end = sol.passes.last()?.unknowns as f64;
    let mut d: f64 = 0.0;
    for (i, p) in sol.passes.iter().enumerate().rev() {
        d = d.max(p.delta_s.unwrap_or(1.0));
        if i == 0 || end > 1.25 * sol.passes[i - 1].unknowns as f64 {
            break;
        }
    }
    (d > 0.05).then(|| {
        format!(
            "The mesh had not settled: its last refinements still moved S by {d:.2}. Allow more unknowns before trusting or correcting by this solve."
        )
    })
}

/// A 3D solve of a design: it (printed copper as the solver has it, sheets),
/// the frequencies (GHz, where the copper with its thickness answers so),
/// S11 and S21 as sizes.
pub type Run = (Made, Vec<f64>, Vec<[f64; 2]>);

/// Trace's own 3D solve of `made`.
pub fn run_of(made: &Made, sol: &crate::fem3d::Solution) -> Run {
    let of = match made {
        Made::Printed(p) => Made::Printed(Box::new(p.as_sheets())),
        m => m.clone(),
    };
    let up = lift(&of);
    (of, sol.f.iter().map(|f| f * up).collect(), sizes_of(sol))
}

/// How much a 3D solve's frequencies went up for the copper's thickness.
pub fn lift(of: &Made) -> f64 {
    match of {
        Made::Printed(p) => p.lift(),
        _ => 1.0,
    }
}

/// A solve or a measurement of `made` from a Touchstone file (HFSS, a
/// network analyser), thinned to what a correction needs.
pub fn run_from_file(made: &Made, text: &str) -> Result<Run, String> {
    let n = crate::touchstone::parse(text, 2)?;
    let [lo, hi] = made.edges();
    if n.f.iter().filter(|f| **f >= lo && **f <= hi).count() < 5 {
        return Err(format!(
            "the file has too few points between {lo:.4} and {hi:.4} GHz, this filter's band"
        ));
    }
    let step = n.f.len().div_ceil(150);
    let pick = |i: &usize| i.is_multiple_of(step);
    let size = |z: &crate::fdtd::Cx| z.re.hypot(z.im);
    Ok((
        made.clone(),
        (0..n.f.len()).filter(pick).map(|i| n.f[i]).collect(),
        (0..n.f.len())
            .filter(pick)
            .map(|i| [size(&n.s[i][0]), size(&n.s[i][2])])
            .collect(),
    ))
}

/// A drawing, mm: outline, metal, and round things (x, y, diameter).
#[derive(Clone, Debug, Default)]
pub struct Sketch {
    pub frame: Rect,
    pub metal: Vec<Rect>,
    /// Metal of other (convex) shapes.
    pub shapes: Vec<Vec<[f64; 2]>>,
    pub rounds: Vec<[f64; 3]>,
    /// Metal on the other face.
    pub under: Vec<Rect>,
}

pub fn design(a: &Ask) -> Result<Made, String> {
    let most = if a.family == Family::Suspended {
        17
    } else {
        11
    };
    if a.band.order > most || (a.band.order < 1 && a.family != Family::Suspended) || a.low > 17 {
        return Err(format!("The order must be from 1 to {most}."));
    }
    if let Shape::Chebyshev(r) = a.band.shape {
        if !(0.001..=3.0).contains(&r) {
            return Err("The ripple must be from 0.001 to 3 dB.".into());
        }
    }
    if !(0.0..=20.0).contains(&a.rough) {
        return Err("The roughness must be from 0 to 20 µm.".into());
    }
    let sub = Sub {
        rough: a.rough,
        ..a.sub
    };
    Ok(match a.family {
        Family::Printed(kind) | Family::Film(kind) => {
            Made::Printed(Box::new(Printed::design(Spec {
                z0: a.z0,
                zr: a.zr,
                z_hi: a.z_hi,
                z_lo: a.z_lo,
                via: a.via,
                ..Spec::new(kind, sub, a.band)
            })?))
        }
        Family::Cavity(kind) => {
            if !(a.band.lo > 0.0 && a.band.hi > a.band.lo) {
                return Err("The band's upper edge must lie over its lower one.".into());
            }
            let mut s = Spec::in_a_box(kind, a.band);
            s.z0 = a.z0;
            if let Some(c) = a.cavity {
                s.cavity = Some(c);
            }
            if let Some(c) = &mut s.cavity {
                c.rough = a.rough;
            }
            Made::Printed(Box::new(Printed::design(s)?))
        }
        Family::Siw => {
            let mut s = SiwSpec::new(
                a.band,
                Sub {
                    strip: false,
                    ..sub
                },
                a.via,
            );
            s.z0 = a.z0;
            if a.siw[1] > 0.0 {
                s = s.every(a.siw[1]);
            }
            if a.siw[0] > 0.0 {
                s.a = a.siw[0];
            }
            Made::Siw(Box::new(SiwFilter::design(s)?))
        }
        Family::Waveguide => {
            let mut s = IrisSpec::new(a.band);
            if let Some([w, h, t]) = a.guide {
                (s.a, s.b, s.t) = (w, h, t);
            }
            s.rough = a.rough;
            Made::Waveguide(IrisFilter::design(s)?)
        }
        Family::Helical => Made::Helical(Helix::design(a.band, a.z0, a.side, a.rough)?),
        Family::Crystal => Made::Crystal(CrystalFilter::design(
            a.crystal,
            a.band.shape,
            a.band.order,
            a.width_hz,
        )?),
        Family::Lc(p) => Made::Lc(p, a.band, lc(p, a.band, a.z0, a.coil)?),
        Family::Suspended => Made::Suspended(Box::new(Suspended::design(filter_sss::Spec {
            band: a.band,
            low: a.low,
            z0: a.z0,
            channel: Channel {
                a: a.housing[0],
                b: a.housing[1],
                d: sub.h,
                er: sub.er,
                tand: sub.tand,
                rough: a.rough,
            },
            thin: a.thin,
        })?)),
        Family::Ltcc => Made::Ltcc(Box::new(Ltcc::design(
            a.band,
            a.z0,
            Tape {
                er: sub.er,
                tand: sub.tand,
                thin: sub.h,
                room: a.room,
                ..Tape::default()
            },
            a.notch,
        )?)),
        Family::Ceramic => {
            let mut b = Block::new(a.band.f0().max(1e-3));
            if a.side > 0.0 {
                (b.side, b.hole) = (a.side, a.side / 3.6);
            }
            Made::Ceramic(CoaxFilter::design(a.band, a.z0, b, a.rough)?)
        }
    })
}

impl Made {
    /// S11 and S21 at `f` GHz with losses; None where only their sizes are
    /// known.
    pub fn s(&self, f: f64) -> Option<[c64; 2]> {
        match self {
            Made::Printed(p) => Some(p.net_known()?.s(f, p.spec.z0, true)),
            Made::Siw(p) => (f > 1.02 * p.spec.cutoff()).then(|| p.s(f)),
            Made::Waveguide(p) => (f > 1.001 * p.spec.cutoff()).then(|| p.s(f, true)),
            Made::Helical(_) => None,
            Made::Crystal(p) => Some(p.ladder.s(f * 1e9, true)),
            Made::Lc(_, _, l) => Some(l.s(f * 1e9, true)),
            Made::Suspended(p) => Some(p.s(f, true)),
            Made::Ltcc(p) => Some(p.s(f, true)),
            Made::Ceramic(p) => Some(p.s(f, true)),
        }
    }

    /// S11 and S21 in dB at each `f` GHz.
    pub fn response(&self, f: &[f64]) -> Vec<[f64; 2]> {
        match self {
            Made::Printed(p) => p.response(f),
            Made::Siw(p) => p.response(f),
            Made::Waveguide(p) => p.response(f),
            Made::Helical(p) => p.response(f),
            Made::Crystal(p) => p.ladder.response(&hz(f)),
            Made::Lc(_, _, l) => l.response(&hz(f)),
            Made::Suspended(p) => p.response(f),
            Made::Ltcc(p) => p.response(f),
            Made::Ceramic(p) => p.response(f),
        }
    }

    /// The band's edges, GHz (a low-pass's from 0).
    pub fn edges(&self) -> [f64; 2] {
        match self {
            Made::Printed(p) if p.spec.kind.low_pass() => [0.0, p.spec.band.hi],
            Made::Printed(p) => [p.spec.band.lo, p.spec.band.hi],
            Made::Siw(p) => [p.spec.band.lo, p.spec.band.hi],
            Made::Waveguide(p) => [p.spec.band.lo, p.spec.band.hi],
            Made::Helical(p) => [p.band.lo, p.band.hi],
            Made::Crystal(p) => [-0.5, 0.5].map(|k| (p.f0 + k * p.width) / 1e9),
            Made::Lc(Pass::Low, b, _) => [0.0, b.hi],
            Made::Lc(Pass::High, b, _) => [b.lo, 3.0 * b.lo],
            Made::Lc(_, b, _) => [b.lo, b.hi],
            Made::Suspended(p) => {
                let (b, h) = (p.spec.band, !p.over.is_empty());
                let lo = if h { b.lo } else { 0.0 };
                [lo, if p.low.is_empty() { 2.0 * lo } else { b.hi }]
            }
            Made::Ltcc(p) => [p.band.lo, p.band.hi],
            Made::Ceramic(p) => [p.band.lo, p.band.hi],
        }
    }

    /// Where to plot it: `n` frequencies over the band and both skirts.
    pub fn sweep(&self, n: usize) -> Vec<f64> {
        let [lo, hi] = self.edges();
        let w = hi - lo;
        let (a, b) = if lo <= 0.0 {
            (0.02 * hi, 2.5 * hi)
        } else {
            ((lo - 1.5 * w).max(0.02 * lo), hi + 1.5 * w)
        };
        (0..n)
            .map(|i| a + (b - a) * i as f64 / (n.max(2) - 1) as f64)
            .collect()
    }

    /// The dimensions and what else to know, as (what, value).
    pub fn sizes(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = Vec::new();
        let mut put = |a: String, b: String| v.push((a, b));
        let mm = |x: f64| format!("{x:.3} mm");
        match self {
            Made::Printed(p) => {
                if let (Some(c), Some((s, rods))) = (&p.spec.cavity, p.rods()) {
                    put(
                        "Box inside".into(),
                        format!("{:.2} × {:.2} × {:.2} mm", s[0], s[1], s[2]),
                    );
                    put("Rods".into(), format!("Ø {} mm", c.rod));
                    for (i, r) in rods.iter().enumerate() {
                        put(
                            format!("Rod {}", i + 1),
                            format!(
                                "{:.3} mm long, at x = {:.3} mm, from the {}",
                                r.hi - r.lo,
                                r.x,
                                if r.floor { "floor" } else { "lid" }
                            ),
                        );
                    }
                    put("Tap over the grounded end".into(), mm(p.tap));
                    put("Tap wire".into(), format!("Ø {} mm", c.wire));
                    for (i, f) in p.pf.iter().enumerate() {
                        put(
                            format!("Rod {}'s end gap", i + 1),
                            format!("{:.3} mm ({f:.3} pF)", c.end_gap(f * 1e-12)),
                        );
                    }
                    put(
                        "Unloaded Q of a rod".into(),
                        format!("{:.0}", c.q(p.spec.band.f0())),
                    );
                    return v;
                }
                put("Ports' lines".into(), mm(p.wf));
                if p.spec.kind.low_pass() {
                    put("Narrow lines".into(), mm(p.w));
                    put(
                        if p.spec.kind == Kind::Stepped {
                            "Wide pieces".into()
                        } else {
                            "Stubs' width".into()
                        },
                        mm(p.w_lo),
                    );
                } else {
                    put("Strips' width".into(), mm(p.w));
                }
                for (i, g) in p.gaps.iter().enumerate() {
                    put(format!("Gap {}", i + 1), mm(*g));
                }
                for (i, l) in p.len.iter().enumerate() {
                    put(format!("Length {}", i + 1), mm(*l));
                }
                if p.fold > 0.0 && p.spec.kind == Kind::Hairpin {
                    put("Between a hairpin's arms".into(), mm(p.fold));
                }
                if p.tap > 0.0 {
                    put("Tap from the root".into(), mm(p.tap));
                }
                for (i, f) in p.pf.iter().enumerate() {
                    put(format!("Capacitor {}", i + 1), format!("{f:.3} pF"));
                }
                let b = p.board();
                put(
                    "Size".into(),
                    format!("{:.1} × {:.1} mm", b[2] - b[0], b[3] - b[1]),
                );
            }
            Made::Siw(p) => {
                let s = &p.spec;
                put("Rows of vias".into(), format!("{:.3} mm apart", s.a));
                put("Vias".into(), format!("Ø {} mm, every {:.3} mm", s.d, s.p));
                put(
                    "Acts as a guide".into(),
                    format!("{:.3} mm wide, from {:.2} GHz", s.wide(), s.cutoff()),
                );
                for (i, (w, m)) in p.open.iter().zip(&p.more).enumerate() {
                    put(
                        format!("Window {}", i + 1),
                        format!("{w:.3} mm open, {} posts a side", m + 1),
                    );
                }
                for (i, l) in p.len.iter().enumerate() {
                    put(format!("Cavity {}", i + 1), mm(*l));
                }
                put("Microstrip".into(), mm(p.line));
                put(
                    "Taper".into(),
                    format!("{:.2} mm wide, {:.2} mm long", p.taper[0], p.taper[1]),
                );
                let b = p.frame();
                put(
                    "Size".into(),
                    format!("{:.1} × {:.1} mm", b[2] - b[0], b[3] - b[1]),
                );
                put("Unloaded Q of a cavity".into(), format!("{:.0}", s.q()));
            }
            Made::Waveguide(p) => {
                put("Guide".into(), format!("{} × {} mm", p.spec.a, p.spec.b));
                put("Irises' thickness".into(), mm(p.spec.t));
                for (i, w) in p.open.iter().enumerate() {
                    put(format!("Opening {}", i + 1), mm(*w));
                }
                for (i, l) in p.len.iter().enumerate() {
                    put(format!("Cavity {}", i + 1), mm(*l));
                }
                put("Length".into(), mm(p.total()));
                put(
                    "Unloaded Q of a cavity".into(),
                    format!("{:.0}", p.spec.q()),
                );
            }
            Made::Helical(h) => {
                put(
                    "Each can inside".into(),
                    format!("{:.1} × {:.1} × {:.1} mm", h.side, h.side, h.high),
                );
                put(
                    "Coil".into(),
                    format!(
                        "{:.2} turns, mean Ø {:.2} mm, {:.2} mm long",
                        h.turns, h.dia, h.long
                    ),
                );
                put("Wire".into(), format!("Ø {:.2} mm", h.wire));
                put(
                    "Tap".into(),
                    format!("{:.3} turns over the grounded end", h.tap),
                );
                for (i, o) in h.open.iter().enumerate() {
                    put(
                        format!("Opening {} – {}", i + 1, i + 2),
                        format!("{o:.2} mm high, level with the coils' open end"),
                    );
                }
                put("Unloaded Q".into(), format!("{:.0}", h.q));
                put("Coil's impedance".into(), format!("{:.0} Ω", h.zc));
            }
            Made::Crystal(p) => {
                put(
                    "Crystal".into(),
                    format!(
                        "{:.6} MHz, Cm {:.1} fF, Q {:.0}",
                        p.crystal.fs / 1e6,
                        p.crystal.cm() * 1e15,
                        p.crystal.q()
                    ),
                );
                put("Mid-band".into(), format!("{:.6} MHz", p.f0 / 1e6));
                put("Ports".into(), format!("{:.0} Ω", p.ladder.r));
                if let Some((c, l)) = l_match(p.ladder.r, 50.0, p.f0) {
                    put(
                        "Match to 50 Ω".into(),
                        format!(
                            "{}F across the {} side, {}H in line",
                            si(c),
                            if p.ladder.r > 50.0 {
                                "filter's"
                            } else {
                                "50 Ω"
                            },
                            si(l)
                        ),
                    );
                }
                v.extend(p.ladder.list());
            }
            Made::Suspended(p) => {
                let h = &p.channel;
                let long = p.copper().1;
                put(
                    "Housing inside".into(),
                    format!("{long:.1} × {:.1} × {:.1} mm", h.a, h.b),
                );
                put("Ports' lines".into(), mm(p.port));
                if !p.over.is_empty() {
                    put("Overlapping strips' width".into(), mm(p.wide));
                    put("Between the overlaps".into(), mm(p.gap));
                }
                for (i, l) in p.over.iter().enumerate() {
                    put(format!("Overlap {}", i + 1), mm(*l));
                    if let Some(s) = p.stubs.get(i) {
                        put(format!("Strip to the wall {}", i + 1), mm(*s));
                    }
                }
                put("Narrow strips' width".into(), mm(p.spec.thin));
                if !p.low.is_empty() {
                    put("Patches' width".into(), mm(p.patch));
                }
                for (i, l) in p.low.iter().enumerate() {
                    let what = if i % 2 == 0 { "Narrow strip" } else { "Patch" };
                    put(format!("{what} {}", i / 2 + 1), mm(*l));
                }
            }
            Made::Ltcc(p) => {
                let plates = |q: &crate::filter_ltcc::Plates| {
                    format!(
                        "{:.2} pF: {} plates {:.2} × {:.2} mm",
                        q.pf, q.plates, q.size[0], q.size[1]
                    )
                };
                for (i, s) in p.stages.iter().enumerate() {
                    let (q, n) = (&p.coils[i], i + 1);
                    let at = if s.ground { "to ground" } else { "in line" };
                    put(
                        format!("Coil {n}, {at}"),
                        format!(
                            "{:.2} nH: {:.0} turns over {:.2} × {:.2} mm, Q {:.0}",
                            q.nh,
                            q.turns,
                            q.size[0],
                            q.size[1],
                            2.0 * std::f64::consts::PI * p.band.f0().sqrt() * q.nh / q.ohm
                        ),
                    );
                    put(format!("Capacitor {n}, {at}"), plates(&p.plates[i]));
                    if let Some(m) = &p.more[i] {
                        let t = if s.ground {
                            "under coil"
                        } else {
                            "across coil"
                        };
                        put(format!("Capacitor {t} {n}"), plates(m));
                    }
                }
                put("Strips".into(), format!("{} mm wide", p.tape.strip));
                put(
                    "Between plates, turns".into(),
                    format!("{}, {} mm", p.tape.thin, p.tape.thick),
                );
            }
            Made::Ceramic(p) => {
                let b = &p.block;
                put(
                    "Blocks".into(),
                    format!("{0} × {0} mm, hole Ø {1:.2} mm", b.side, b.hole),
                );
                put("Ceramic".into(), format!("dielectric constant {}", b.er));
                for (i, l) in p.len.iter().enumerate() {
                    put(format!("Block {}", i + 1), format!("{l:.3} mm long"));
                }
                for (i, c) in p.pf.iter().enumerate() {
                    put(format!("Capacitor {}", i + 1), format!("{c:.3} pF"));
                }
                put(
                    "Impedance, Q of a block".into(),
                    format!("{:.1} Ω, {:.0}", b.impedance(), b.q(p.band.f0(), p.rough)),
                );
                let s = p.size();
                put("Size".into(), format!("{:.1} × {:.1} mm", s[0], s[1]));
            }
            Made::Lc(_, _, l) => {
                put("Ports".into(), format!("{} Ω", l.r));
                v.extend(l.list());
            }
        }
        v
    }

    /// What to beware of.
    pub fn warnings(&self, min_mm: f64) -> Vec<String> {
        match self {
            Made::Printed(p) if p.spec.cavity.is_none() => p.warnings(min_mm),
            Made::Printed(p) => {
                let mut v = Vec::new();
                if let Some(c) = &p.spec.cavity {
                    let g = (p.pf.iter())
                        .map(|f| c.end_gap(f * 1e-12))
                        .fold(f64::MAX, f64::min);
                    if g < 0.4 {
                        v.push(format!("A rod ends {g:.2} mm from the lid: leave more and tune it with a screw."));
                    }
                }
                if p.miss > 0.05 {
                    v.push("The best dimensions still miss the ideal response.".into());
                }
                v
            }
            Made::Siw(p) => p.warnings(),
            Made::Waveguide(p) if p.miss > 0.05 => {
                vec!["The best dimensions still miss the ideal response.".into()]
            }
            Made::Helical(_) => vec![
                "From handbook curves, good to some percent and not solved in 3D: give each can a tuning screw, and openings that can be filed."
                    .into(),
            ],
            Made::Crystal(p) => {
                let mut v = vec![
                    "Sort the crystals: their frequencies should agree within a tenth of the bandwidth.".into(),
                ];
                if p.miss > 0.05 {
                    v.push("The best values still miss the ideal response: a narrower band fits these crystals better.".into());
                }
                v
            }
            Made::Suspended(p) => p.warnings(),
            Made::Ltcc(p) => p.warnings(),
            Made::Ceramic(p) => {
                let mut v = vec![format!(
                    "The blocks pass a band again near {:.2} GHz, three times the middle or a little less.",
                    2.85 * p.band.f0()
                )];
                if p.miss > 0.05 {
                    v.push("The best values still miss the ideal response.".into());
                }
                v
            }
            _ => Vec::new(),
        }
    }

    pub fn sketch(&self) -> Option<Sketch> {
        match self {
            Made::Printed(p) => {
                if let Some((s, rods)) = p.rods() {
                    let r = p.w / 2.0;
                    let mut metal: Vec<Rect> = (rods.iter())
                        .map(|q| [q.x - r, q.lo, q.x + r, q.hi])
                        .collect();
                    let a = p.wf / 2.0;
                    let last = rods.len() - 1;
                    for (i, x0, x1) in [(0, 0.0, rods[0].x), (last, rods[last].x, s[0])] {
                        let y = if rods[i].floor { p.tap } else { s[2] - p.tap };
                        metal.push([x0, y - a, x1, y + a]);
                    }
                    return Some(Sketch {
                        frame: [0.0, 0.0, s[0], s[2]],
                        metal,
                        ..Default::default()
                    });
                }
                let (metal, rounds) = p.copper();
                Some(Sketch {
                    frame: p.board(),
                    metal,
                    rounds,
                    ..Default::default()
                })
            }
            Made::Siw(p) => Some(Sketch {
                frame: p.frame(),
                metal: p.flats().0,
                shapes: p.flats().1,
                rounds: p.holes(),
                ..Default::default()
            }),
            Made::Waveguide(p) => {
                let (a, t) = (p.spec.a, p.spec.t);
                let mut x = a / 2.0;
                let mut metal = Vec::new();
                for (i, w) in p.open.iter().enumerate() {
                    let fin = (a - w) / 2.0;
                    metal.push([x, 0.0, x + t, fin]);
                    metal.push([x, a - fin, x + t, a]);
                    x += t + p.len.get(i).copied().unwrap_or(a / 2.0);
                }
                Some(Sketch {
                    frame: [0.0, 0.0, x, a],
                    metal,
                    ..Default::default()
                })
            }
            Made::Helical(h) => {
                // The walls between the cans, and every coil's turns cut
                // through.
                let n = h.band.order as f64;
                let wall = 0.03 * h.side;
                let step = h.side + wall;
                let foot = (h.high - h.long) / 2.0;
                let mut metal = Vec::new();
                let mut rounds = Vec::new();
                for (i, o) in h.open.iter().enumerate() {
                    let x = (i as f64 + 1.0) * step - wall;
                    let top = foot + h.long;
                    metal.push([x, 0.0, x + wall, (top - o).max(0.0)]);
                }
                for i in 0..h.band.order {
                    let x = i as f64 * step + h.side / 2.0;
                    let turns = h.turns.floor() as usize;
                    for k in 0..=turns {
                        let y = foot + h.long * k as f64 / h.turns;
                        rounds.push([x - h.dia / 2.0, y, h.wire]);
                        let y = y + 0.5 * h.long / h.turns;
                        if y <= foot + h.long {
                            rounds.push([x + h.dia / 2.0, y, h.wire]);
                        }
                    }
                }
                Some(Sketch {
                    frame: [0.0, 0.0, n * step - wall, h.high],
                    metal,
                    rounds,
                    ..Default::default()
                })
            }
            Made::Suspended(p) => {
                let (c, long) = p.copper();
                let one = |up: bool| c.iter().filter(move |q| q.1 == up).map(|q| q.0);
                Some(Sketch {
                    frame: [0.0, 0.0, long, p.channel.a],
                    metal: one(true).collect(),
                    under: one(false).collect(),
                    ..Default::default()
                })
            }
            Made::Ceramic(p) => {
                let (s, d) = (p.block.side, p.apart());
                let size = p.size();
                let x = |i: usize| i as f64 * (s + d);
                Some(Sketch {
                    frame: [0.0, 0.0, size[0], size[1]],
                    metal: (p.len.iter().enumerate())
                        .map(|(i, l)| [x(i), 0.0, x(i) + s, *l])
                        .collect(),
                    ..Default::default()
                })
            }
            Made::Ltcc(p) => {
                // Not a layout: each stage's coil, and its largest plates
                // under it.
                let ([w, h], d) = (p.tape.room, 0.15);
                let mut metal = Vec::new();
                for (i, (q, c)) in p.coils.iter().zip(&p.plates).enumerate() {
                    let x = d + i as f64 * (w + d);
                    let (a, b, t) = (q.size[0], q.size[1], p.tape.strip);
                    let (x1, y1) = (x + a + t, h + 2.0 * d + b + t);
                    let y = h + 2.0 * d;
                    metal.push([x, y, x + t, y1]);
                    metal.push([x1 - t, y, x1, y1]);
                    metal.push([x, y, x1, y + t]);
                    metal.push([x, y1 - t, x1, y1]);
                    metal.push([x, d, x + c.size[0], d + c.size[1]]);
                }
                let n = p.stages.len() as f64;
                Some(Sketch {
                    frame: [0.0, 0.0, d + n * (w + d), 2.0 * h + 3.0 * d],
                    metal,
                    ..Default::default()
                })
            }
            Made::Crystal(_) | Made::Lc(..) => None,
        }
    }

    /// Its copper for a board's layer `layer` over `ground` (two stripline
    /// grounds: the first and the last), if it is any.
    pub fn clip(&self, layer: u8, ground: [u8; 2]) -> Option<crate::select::Clip> {
        match self {
            Made::Printed(p) if p.spec.cavity.is_none() => Some(p.clip(layer, ground)),
            Made::Siw(p) => Some(p.clip(layer, ground)),
            _ => None,
        }
    }

    /// The laminate it was made for, when it is copper on a board.
    pub fn laminate(&self) -> Option<Sub> {
        match self {
            Made::Printed(p) if p.spec.cavity.is_none() => Some(p.spec.sub),
            Made::Siw(p) => Some(p.spec.sub),
            _ => None,
        }
    }

    /// A board of its own.
    pub fn to_board(&self) -> Result<crate::Board, String> {
        match self {
            Made::Printed(p) => p.to_board(),
            Made::Siw(p) => Ok(p.to_board()),
            Made::Suspended(p) => Ok(p.to_board()),
            _ => Err("Only a printed, suspended or SIW filter is a board.".into()),
        }
    }

    pub fn ladder(&self) -> Option<&Ladder> {
        match self {
            Made::Crystal(p) => Some(&p.ladder),
            Made::Lc(_, _, l) => Some(l),
            _ => None,
        }
    }

    /// For the 3D field solver.
    pub fn model(&self) -> Result<crate::fem3d::Model, String> {
        match self {
            Made::Printed(p) => p.model(),
            Made::Siw(p) => Ok(p.model(false)),
            Made::Waveguide(p) => Ok(p.model()),
            Made::Suspended(p) => Ok(p.model()),
            Made::Helical(_) => {
                Err("A helical filter has no 3D model yet: it stands on handbook curves.".into())
            }
            _ => Err("A filter of parts has no 3D model.".into()),
        }
    }

    /// The same for HFSS, nothing made simpler.
    pub fn model_whole(&self) -> Result<crate::fem3d::Model, String> {
        match self {
            Made::Siw(p) => Ok(p.model(true)),
            _ => self.model(),
        }
    }

    /// The HFSS script, the metal with its own thickness.
    pub fn hfss(&self, unknowns: usize, title: &str) -> Result<crate::hfss::Export, String> {
        let copper = match self {
            Made::Printed(p) if p.spec.cavity.is_none() => p.spec.sub.t,
            Made::Siw(p) => p.spec.sub.t,
            Made::Suspended(_) => filter_sss::THICK,
            _ => crate::hfss::Options::default().copper,
        };
        Ok(crate::hfss::script_with(
            &self.model_whole()?,
            &self.setup(unknowns),
            title,
            &crate::hfss::Options {
                copper,
                ..Default::default()
            },
        ))
    }

    /// The model to solve here: with its copper's thickness where that
    /// counts (an HFSS script gives its sheets that itself).
    pub fn solved(&self) -> Result<crate::fem3d::Model, String> {
        let m = self.model()?;
        Ok(match self {
            Made::Suspended(_) => m.thick(filter_sss::THICK),
            _ => m,
        })
    }

    /// How to solve that model: over the band and its skirts.
    pub fn setup(&self, unknowns: usize) -> crate::fem3d::Setup {
        let [lo, hi] = self.edges();
        let z = match self {
            Made::Printed(p) => Some(p.spec.z0),
            Made::Suspended(p) => Some(p.spec.z0),
            // Half the filter, half the line.
            Made::Siw(p) => Some(2.0 * p.spec.z0),
            _ => None,
        };
        let sweep = if lo <= 0.0 {
            (1..=36).map(|i| hi * 0.05 * f64::from(i)).collect()
        } else if hi > 1.4 * lo {
            (0..=48)
                .map(|i| 0.6 * lo * (1.4 * hi / (0.6 * lo)).powf(f64::from(i) / 48.0))
                .collect()
        } else {
            (-24..=24)
                .map(|i| (lo + hi) / 2.0 + f64::from(i) * (hi - lo) / 16.0)
                .collect()
        };
        let start = match self {
            Made::Suspended(p) if unknowns > 0 => p
                .model()
                .thick(filter_sss::THICK)
                .layered(hi.max(lo), unknowns / 7),
            _ => None,
        };
        crate::fem3d::Setup {
            start,
            f_adapt: if lo <= 0.0 { hi } else { (lo * hi).sqrt() },
            sweep,
            max_unknowns: unknowns,
            max_passes: 14,
            z_ref: z,
            order: 2,
            // Sharp resonances: one refinement that moves little is no sign
            // of a settled mesh.
            delta_s: 0.003,
            also: if lo <= 0.0 {
                vec![hi / 2.0]
            } else {
                vec![lo, hi]
            },
            ..Default::default()
        }
    }

    /// What a run was made of, to work on again.
    pub fn as_board(&self) -> Made {
        match self {
            Made::Printed(p) => Made::Printed(Box::new(p.as_board())),
            m => m.clone(),
        }
    }

    /// This filter with the sizes `sizes` (mm, in the list's order) in
    /// place of its own: the copper a measurement is of, where that was not
    /// the design as it comes out now. None if their number does not fit.
    pub fn built(&self, sizes: &[f64]) -> Option<Made> {
        match self {
            Made::Printed(p) => Some(Made::Printed(Box::new(p.built(sizes)?))),
            Made::Suspended(p) => Some(Made::Suspended(Box::new(p.built(sizes)?))),
            _ => None,
        }
    }

    /// The next copper to try, from the 3D solves so far (this one's the
    /// last).
    pub fn corrected(&self, runs: &[Run]) -> Option<Made> {
        if let Made::Siw(p) = self {
            let runs: Vec<SiwSolve> = (runs.iter())
                .filter_map(|(m, f, s)| match m {
                    Made::Siw(q) => Some(SiwSolve {
                        of: (**q).clone(),
                        f: f.clone(),
                        s: s.clone(),
                    }),
                    _ => None,
                })
                .collect();
            return Some(Made::Siw(Box::new(p.corrected(&runs))));
        }
        if let Made::Suspended(p) = self {
            let runs: Vec<_> = (runs.iter())
                .filter_map(|(m, f, s)| match m {
                    Made::Suspended(q) => Some((&**q, &f[..], &s[..])),
                    _ => None,
                })
                .collect();
            return Some(Made::Suspended(Box::new(p.corrected(&runs))));
        }
        let Made::Printed(p) = self else {
            return None;
        };
        let runs: Vec<Solve> = (runs.iter())
            .filter_map(|(m, f, s)| match m {
                Made::Printed(q) => Some(Solve {
                    of: (**q).clone(),
                    f: f.iter().map(|f| f / q.lift()).collect(),
                    s: s.clone(),
                }),
                _ => None,
            })
            .collect();
        Some(Made::Printed(Box::new(p.corrected(&runs))))
    }

    /// A Touchstone file (.s2p) of the design's own response.
    pub fn touchstone(&self) -> Result<String, String> {
        let (z, turned) = match self {
            Made::Printed(p) => (p.spec.z0, false),
            Made::Siw(p) => (p.spec.z0, true),
            Made::Waveguide(_) => (50.0, true),
            Made::Crystal(p) => (p.ladder.r, false),
            Made::Lc(_, _, l) => (l.r, false),
            Made::Suspended(p) => (p.spec.z0, false),
            Made::Ltcc(p) => (p.z0, false),
            Made::Ceramic(p) => (p.z0, false),
            Made::Helical(_) => {
                return Err("Only the sizes of a helical filter's S are known.".into())
            }
        };
        let mut o = String::from("! A filter designed in Trace; the same from either end\n");
        if turned {
            o += "! Referred to the waveguide's own impedance\n";
        }
        let _ = writeln!(o, "# GHz S RI R {z}");
        for f in self.sweep(401) {
            if let Some([a, b]) = self.s(f) {
                let _ = writeln!(
                    o,
                    "{f:.9} {:.7} {:.7} {:.7} {:.7} {:.7} {:.7} {:.7} {:.7}",
                    a.re, a.im, b.re, b.im, b.re, b.im, a.re, a.im
                );
            }
        }
        Ok(o)
    }
}

fn hz(f: &[f64]) -> Vec<f64> {
    f.iter().map(|f| f * 1e9).collect()
}

/// A 3D solve's S11 and S21 as sizes, by frequency.
pub fn sizes_of(sol: &crate::fem3d::Solution) -> Vec<[f64; 2]> {
    sol.s.iter().map(|s| [size(s[0]), size(s[2])]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The newer kinds, as the window first has them.
    #[test]
    fn each_new_kind_comes_out() {
        for f in [
            Family::Film(Kind::Interdigital),
            Family::Suspended,
            Family::Ltcc,
            Family::Ceramic,
        ] {
            let m = design(&Ask::new(f)).unwrap();
            let [lo, hi] = m.edges();
            let q = m.response(&[lo, (lo * hi).sqrt(), hi, 0.7 * lo, 1.4 * hi]);
            assert!(q[..3].iter().all(|r| r[1] > -4.0), "{f:?} {q:?}");
            assert!(q[3..].iter().all(|r| r[1] < -15.0), "{f:?} {q:?}");
            assert!(!m.sizes().is_empty() && m.touchstone().is_ok());
            if let Ok(b) = m.to_board() {
                assert!(!b.geometry.polygons.is_empty() || !b.geometry.tracks.is_empty());
                let e = m.hfss(100_000, "x").unwrap().script;
                assert_eq!(e.contains("gold"), matches!(f, Family::Film(_)));
            }
        }
    }

    /// The same hairpin with its copper as sheets and as solid metal
    /// 0.035 mm thick (TRACE_N unknowns).
    #[test]
    #[ignore]
    fn thick_copper_moves_a_hairpin() {
        let n = std::env::var("TRACE_N").map_or(200_000, |n| n.parse().unwrap());
        let made = design(&Ask::new(Family::Printed(Kind::Hairpin))).unwrap();
        for thick in [false, true] {
            let mut m = made.model().unwrap();
            if thick {
                let flat = |s: &crate::fem3d::Sheet| s.at < 1e-9;
                for s in m.sheets.iter().filter(|s| !flat(s)) {
                    let span = |k: usize| {
                        (s.poly.iter()).fold([f64::MAX, f64::MIN], |a, p| {
                            [a[0].min(p[k] * 1e3), a[1].max(p[k] * 1e3)]
                        })
                    };
                    let (x, y, z) = (span(0), span(1), s.at * 1e3);
                    let mut b =
                        crate::antenna::dbox([x[0], y[0], z], [x[1], y[1], z + 0.035], 1.0, 0.0);
                    b.fill = crate::fem3d::Fill::Pec { net: s.net };
                    m.solids.push(b);
                }
                m.sheets.retain(flat);
            }
            let r = crate::fem3d::solve(&m, &made.setup(n), |_| true).unwrap();
            for p in &r.passes {
                println!("thick {thick} pass {} dS {:?}", p.unknowns, p.delta_s);
            }
            for (f, s) in r.f.iter().zip(sizes_of(&r)) {
                let d = s.map(|v| 20.0 * v.max(1e-9).log10());
                println!("{thick},{f:.4},{:.3},{:.3}", d[0], d[1]);
            }
        }
    }

    /// Copper of 35 um raises a hairpin on 0.5 mm about 1 %, and a solve that answers as sheets do asks for no change.
    #[test]
    fn thickness_is_no_fault_of_the_dimensions() {
        let m = design(&Ask::new(Family::Printed(Kind::Hairpin))).unwrap();
        let Made::Printed(p) = &m else { panic!() };
        let q = p.as_sheets();
        println!("lift {}", q.lift());
        assert!((1.005..1.02).contains(&q.lift()));
        assert_eq!(q.as_board().lift(), 1.0);
        let f = m.sweep(61);
        let s: Vec<[f64; 2]> = (q.response(&f).iter())
            .map(|r| r.map(|d| 10f64.powf(d / 20.0)))
            .collect();
        let up = f.iter().map(|f| f * q.lift()).collect();
        let run = (Made::Printed(Box::new(q)), up, s);
        let Some(Made::Printed(n)) = m.corrected(&[run]) else {
            panic!()
        };
        for (a, b) in n.len.iter().zip(&p.len) {
            assert!((a / b - 1.0).abs() < 2e-3, "{a} {b}");
        }
    }

    /// A file of a solve corrects like a solve: here the design's own
    /// response, which asks for no change.
    #[test]
    fn a_touchstone_file_corrects_a_filter() {
        let m = design(&Ask::new(Family::Siw)).unwrap();
        let run = run_from_file(&m, &m.touchstone().unwrap()).unwrap();
        assert!(run.1.len() <= 150);
        let k = run.1.len() / 2;
        let own = 10f64.powf(m.response(&run.1)[k][1] / 20.0);
        assert!((run.2[k][1] - own).abs() < 1e-3);
        assert!(m.corrected(&[run]).is_some());
        assert!(run_from_file(&m, "# GHz S MA R 50\n1 0 0 1 0 1 0 0 0\n").is_err());
    }

    /// HFSS gets copper with its thickness in a printed filter, and a
    /// guide's S without 50 ohm in it.
    #[test]
    fn hfss_scripts_of_filters_give_true_loss_and_ports() {
        let script = |family: Family| {
            let m = design(&Ask::new(family)).unwrap();
            crate::hfss::script(&m.model_whole().unwrap(), &m.setup(100_000), "t").script
        };
        let printed = script(Family::Printed(Kind::Hairpin));
        assert!(printed.contains("COPPER = 0.035") && printed.contains("step(\"copper 1\""));
        assert!(printed.contains("[\"All\"], True, 50"));
        let guide = script(Family::Waveguide);
        assert!(guide.contains("[\"All\"], False, 50"));
        assert!(!guide.contains("COPPER ="));
    }

    #[test]
    fn every_family_designs_and_says_what_it_made() {
        for (word, family) in Family::all() {
            if matches!(family, Family::Printed(k) if !k.low_pass()) {
                continue; // filter_copper's own tests (slow)
            }
            let m = design(&Ask::new(family)).unwrap_or_else(|e| panic!("{word}: {e}"));
            let [lo, hi] = m.edges();
            let mid = if lo <= 0.0 {
                hi / 2.0
            } else {
                (lo * hi).sqrt()
            };
            let r = m.response(&[mid])[0];
            if family == Family::Lc(Pass::Stop) {
                assert!(r[1] < -15.0, "{word} {r:?}");
            } else {
                assert!(r[1] > -4.0 && r[0] < -12.0, "{word} {r:?}");
            }
            assert!(m.sizes().len() > 3, "{word}");
            assert_eq!(m.touchstone().is_ok(), family != Family::Helical);
            assert!(m.sketch().is_some() || m.ladder().is_some());
        }
    }

    #[test]
    fn rough_metal_loses_more_in_every_kind() {
        for (word, family) in Family::all() {
            if matches!(
                family,
                Family::Crystal | Family::Lc(_) | Family::Ltcc | Family::Film(_)
            ) || matches!(family, Family::Printed(k) if !k.low_pass())
            {
                continue; // parts, and the slow ones that share the lines
            }
            let mut a = Ask::new(family);
            let mid = |a: &Ask| {
                let m = design(a).unwrap();
                let [lo, hi] = m.edges();
                let f = if lo <= 0.0 {
                    hi / 2.0
                } else {
                    (lo * hi).sqrt()
                };
                -m.response(&[f])[0][1]
            };
            let smooth = mid(&a);
            a.rough = 3.0;
            let rough = mid(&a);
            println!("{word}: {smooth:.4} dB, rough {rough:.4}");
            assert!(rough > 1.05 * smooth && rough < 2.2 * smooth, "{word}");
        }
    }

    #[test]
    fn an_siw_board_is_whole() {
        let m = design(&Ask::new(Family::Siw)).unwrap();
        let b = m.to_board().unwrap();
        let v = crate::drc::check(&b, 100);
        let bad: Vec<_> = (v.iter())
            .filter(|v| !format!("{:?}", v.kind).contains("Edge"))
            .collect();
        assert!(bad.is_empty(), "{:?}", bad.first());
        let c = m.clip(0, [0, 1]).unwrap();
        assert_eq!(c.vias.len(), b.geometry.vias.len());
    }
}
