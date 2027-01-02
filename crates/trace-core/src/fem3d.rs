//! 3D frequency-domain finite-element solver (HFSS-style).
//!
//! The model is a box of space holding dielectric solids, perfect-conductor
//! solids and zero-thickness conductor sheets. It is cut into tetrahedra
//! (each cell of a graded grid that lands on every solid's faces split six
//! ways, Kuhn's split, so neighbours always share whole faces). The
//! electric field is first-order Whitney (Nedelec) edge elements: one
//! unknown per edge, the field's tangential part along it.
//!
//! Each wave port is a rectangle on a face of the box. Its mode comes from a
//! 2D solve on the port's own triangles: quasi-TEM ports (lines) solve
//! Laplace with the signal conductor at 1 V for the field, the capacitance
//! with and without the dielectrics for Er,eff and Z0; waveguide ports take
//! the TE10 mode. The port absorbs that mode and launches it with unit
//! amplitude; the other walls are perfect conductor or a first-order
//! radiation boundary.
//!
//! Adaptive meshing, as HFSS does it: solve at one frequency, estimate each
//! tetrahedron's error (its residual and the jumps of the field across its
//! faces), split the worst share of them (longest-edge bisection, Rivara,
//! which keeps the mesh conforming and the shapes from degrading), solve
//! again, and stop once no S-parameter moves by more than the target ΔS
//! between passes. The final mesh then sweeps the band.

#![allow(
    clippy::needless_range_loop,
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::map_entry
)]

use std::collections::{BTreeMap, HashMap};

use faer::c32;
pub use faer::c64;
use faer::linalg::solvers::Solve;
use faer::sparse::{SparseColMat, Triplet};
use rayon::prelude::*;

use crate::symfac::{Cx, SymFactor, NO_ROOM};

const C0: f64 = 299_792_458.0;
/// A PML's attenuation across and back at normal incidence, in nepers
/// (7: -61 dB before discretisation).
const PML_LN: f64 = 7.0;
const ETA0: f64 = 376.730_313_668;

/// Terminates ports of an n-port S (row by row): `loads` gives each
/// terminated port and its reflection Γ (short -1, open 1, an impedance Z
/// on reference R: (Z - R)/(Z + R)). The rest stay, in order.
pub fn terminate(s: &[c64], n: usize, loads: &[(usize, c64)]) -> Vec<c64> {
    let ti: Vec<usize> = loads.iter().map(|l| l.0).collect();
    let keep: Vec<usize> = (0..n).filter(|k| !ti.contains(k)).collect();
    let (ne, ni) = (keep.len(), ti.len());
    if ni == 0 {
        return s.to_vec();
    }
    // M = I - S_ii Γ; S' = S_ee + S_ei Γ M⁻¹ S_ie.
    let mut m = vec![czero(); ni * ni];
    for a in 0..ni {
        for b in 0..ni {
            m[a * ni + b] = if a == b { c64::new(1.0, 0.0) } else { czero() }
                - s[ti[a] * n + ti[b]] * loads[b].1;
        }
    }
    let mi = cinv(&m, ni);
    let mut out = vec![czero(); ne * ne];
    for (r, &e) in keep.iter().enumerate() {
        for (c, &f) in keep.iter().enumerate() {
            let mut acc = s[e * n + f];
            for a in 0..ni {
                for b in 0..ni {
                    acc += s[e * n + ti[a]] * loads[a].1 * mi[a * ni + b] * s[ti[b] * n + f];
                }
            }
            out[r * ne + c] = acc;
        }
    }
    out
}

/// Every port's mode: the wave ports', then the lumped ports' (Z0 = R).
fn port_infos(model: &Model, asm: &Assembled) -> Vec<PortInfo> {
    asm.ports
        .iter()
        .map(|p| p.info)
        .chain(model.lumped.iter().map(|l| PortInfo {
            z0: l.r,
            eeff: 1.0,
            beta: 0.0,
        }))
        .collect()
}
/// Largest ratio between neighbouring starting-grid gaps (thin copper and
/// dielectrics would otherwise grade fine lines across the whole box; the
/// adaptive passes refine where it matters).
const GRADE: f64 = 8.0;
/// The share of a lumped port's resistor kept as a local sheet (the rest
/// carries an even current).
const LUMPED_SHEET: f64 = 0.0;
/// The process's resident memory in MB (Linux; 0 elsewhere), for the
/// TRACE_FEM_TIME log.
fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        })
        .map_or(0, |kb| kb / 1024)
}

/// Gives memory freed but still held by the allocator back to the system: a
/// sweep of 772k unknowns held 5 GB of it and was refused its next factor.
pub(crate) fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: glibc's own, callable at any time from any thread.
        unsafe { malloc_trim(0) };
    }
}

/// What this process's control group may still take, in bytes (Linux; its
/// file cache can be let go).
#[cfg(not(windows))]
fn group_room() -> Option<u64> {
    let of = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let num = |p: String| std::fs::read_to_string(p).ok()?.trim().parse::<u64>().ok();
    of.lines()
        .filter_map(|l| {
            let mut w = l.splitn(3, ':').skip(1);
            let (what, path) = (w.next()?, w.next()?);
            let (dir, most, now, cache) = if what.is_empty() {
                let dir = format!("/sys/fs/cgroup{path}");
                (dir, "memory.max", "memory.current", "inactive_file ")
            } else if what == "memory" {
                let dir = format!("/sys/fs/cgroup/memory{path}");
                let now = "memory.usage_in_bytes";
                (dir, "memory.limit_in_bytes", now, "total_inactive_file ")
            } else {
                return None;
            };
            let (most, now) = (num(format!("{dir}/{most}"))?, num(format!("{dir}/{now}"))?);
            let stat = std::fs::read_to_string(format!("{dir}/memory.stat")).unwrap_or_default();
            let cache: u64 = (stat.lines())
                .find_map(|l| l.strip_prefix(cache)?.trim().parse().ok())
                .unwrap_or(0);
            Some(most.saturating_sub(now.saturating_sub(cache)))
        })
        .min()
}

#[cfg(test)]
thread_local! {
    /// What a test says is free.
    static SHORT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Free physical memory in bytes (Linux MemAvailable, Windows
/// GlobalMemoryStatusEx), if known.
pub fn free_memory() -> Option<u64> {
    #[cfg(test)]
    if let Some(b) = SHORT.with(|s| s.get()) {
        return Some(b);
    }
    #[cfg(windows)]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            length: u32,
            load: u32,
            total_phys: u64,
            avail_phys: u64,
            total_page: u64,
            avail_page: u64,
            total_virtual: u64,
            avail_virtual: u64,
            avail_extended: u64,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalMemoryStatusEx(m: *mut MemoryStatusEx) -> i32;
        }
        let mut m = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page: 0,
            avail_page: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended: 0,
        };
        // SAFETY: `m` is a MEMORYSTATUSEX with its length set, as the call
        // requires; it only writes into it.
        let ok = unsafe { GlobalMemoryStatusEx(&mut m) };
        (ok != 0).then_some(m.avail_phys)
    }
    #[cfg(not(windows))]
    {
        let free = std::fs::read_to_string("/proc/meminfo").ok().and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("MemAvailable:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
                .map(|kb| kb * 1024)
        });
        // A container's own limit can lie below that.
        match (free, group_room()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Bytes a solve needs per unknown at its peak (order 2, p-multigrid:
/// patch5 at 609k unknowns peaked at 3.9 GB, patch245 at 603k 3.2 GB).
pub const BYTES_PER_UNKNOWN: f64 = 6_500.0;

/// A default unknowns cap for the memory free now: 85% of it at
/// `BYTES_PER_UNKNOWN`, between 150k and 650k (`fallback` when the free
/// memory is unknown).
pub fn unknowns_for_memory(fallback: usize) -> usize {
    match free_memory() {
        Some(b) => unknowns_for_bytes(b),
        None => fallback,
    }
}

/// The unknowns cap `unknowns_for_memory` gives for `bytes` free, rounded
/// down to 10k.
pub fn unknowns_for_bytes(bytes: u64) -> usize {
    let n = (0.85 * bytes as f64 / BYTES_PER_UNKNOWN) as usize;
    (n / 10_000 * 10_000).clamp(150_000, 650_000)
}

/// Above this many unknowns the iterative solver is used: one single-
/// precision factor serves the points near it (rhcp at 55k: a direct
/// factor took 20 s at each).
const ITER_MIN: usize = 20_000;
/// For order 2 (p-multigrid, which factors only the order-1 block) the
/// iterative solver starts much lower: a direct order-2 factor at 140k
/// unknowns took 7 GB.
const PMG_MIN: usize = 40_000;
/// Up to this many order-2 unknowns the whole matrix is factored in single
/// precision instead (3 GMRES steps; p-multigrid 50-100): patch245 at 179k
/// 82 s against 106, at 417k 45 s a pass against 35. A slot antenna in a
/// PML, which p-multigrid must factor whole, took it 310 steps at 100k,
/// and an edge-mount SMA at 201k 198 s against 17. Above 200k it is no
/// loss worth the risk, so the limit is where memory runs short.
const FULL_MAX: usize = 400_000;
/// Free memory an unknown that takes, without and with a PML (patch245
/// 2.1 GB at 179k, 7 GB at 417k; the slot 7.2 GB at 275k).
const FULL_BYTES: [f64; 2] = [18_000.0, 27_000.0];

/// Past those limits it is still taken where its true size, worked out
/// first, is small: this many products at most (some 30 s on four cores),
/// looked at up to this many unknowns.
const LIGHT_WORK: f64 = 1.2e12;
const LIGHT_MAX: usize = 1_500_000;

/// What a solid is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fill {
    Dielectric {
        er: f64,
        tand: f64,
    },
    /// Perfect conductor; `net` 0 is ground, others are signals.
    Pec {
        net: u32,
    },
}

/// A solid's shape (metres).
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Box {
        lo: [f64; 3],
        hi: [f64; 3],
    },
    /// A cylinder along `axis`, centre `c` in the other two axes (in
    /// increasing axis order), from `lo` to `hi` along the axis.
    Cyl {
        axis: usize,
        c: [f64; 2],
        r: f64,
        lo: f64,
        hi: f64,
    },
    /// An outline in the other two axes (in increasing order), from `lo` to
    /// `hi` along `axis`: a lead cut from sheet metal. The mesh takes its
    /// slanted sides as they are only where the nodes are on them
    /// (`grid_warped`).
    Prism {
        axis: usize,
        poly: Vec<[f64; 2]>,
        lo: f64,
        hi: f64,
    },
    /// Outlines of as many corners each, one after the other along `axis`,
    /// straight from corner to corner between them: a horn's wall, a ridge
    /// that tapers. The mesh must have its sides on the nodes, as `Prism`'s.
    Loft {
        axis: usize,
        rings: Vec<(f64, Vec<[f64; 2]>)>,
    },
}

/// A loft's outline at `z`: nothing past its ends.
pub fn ring_at(rings: &[(f64, Vec<[f64; 2]>)], z: f64, tol: f64) -> Option<Vec<[f64; 2]>> {
    let (first, last) = (rings.first()?, rings.last()?);
    if z < first.0 - tol || z > last.0 + tol {
        return None;
    }
    let z = z.clamp(first.0, last.0);
    let w = rings.windows(2).find(|w| z <= w[1].0)?;
    let t = (z - w[0].0) / (w[1].0 - w[0].0);
    let between = (w[0].1.iter().zip(&w[1].1))
        .map(|(p, q)| [0, 1].map(|k| p[k] + (q[k] - p[k]) * t))
        .collect();
    Some(between)
}

/// The box an outline fits in.
fn outline(poly: &[[f64; 2]]) -> [[f64; 2]; 2] {
    let f = |k: usize| {
        let v = poly.iter().map(|p| p[k]);
        [
            v.clone().fold(f64::MAX, f64::min),
            v.fold(f64::MIN, f64::max),
        ]
    };
    let (a, b) = (f(0), f(1));
    [[a[0], b[0]], [a[1], b[1]]]
}

/// A solid; later solids win where they overlap earlier ones.
#[derive(Clone, Debug, PartialEq)]
pub struct Solid {
    pub shape: Shape,
    pub fill: Fill,
}

/// A zero-thickness conductor in the plane `axis` = `at`: a polygon (in
/// the other two axes, increasing order) minus round holes.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub axis: usize,
    pub at: f64,
    pub poly: Vec<[f64; 2]>,
    /// Holes: capsules (both ends, radius); equal ends make a circle.
    pub holes: Vec<([f64; 2], [f64; 2], f64)>,
    /// A round sheet (centre, radius) in place of the polygon.
    pub disc: Option<([f64; 2], f64)>,
    pub net: u32,
}

/// What a face of the box is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wall {
    Pec,
    Radiation,
    /// A symmetry plane the field runs along (a perfect magnetic wall): half
    /// a model split down its middle. A port it cuts carries half the
    /// current, so its impedance reads double.
    Magnetic,
    /// A perfectly matched layer this thick (mm) inside the box, backed by
    /// perfect conductor: absorbs at any angle, so the air before it can
    /// be thin (the first-order radiation wall wants about λ/4).
    Pml(f64),
}

impl Wall {
    /// Is the box face itself a conductor (a PEC wall, or a PML's back)?
    pub fn is_conductor(self) -> bool {
        matches!(self, Wall::Pec | Wall::Pml(_))
    }

    /// Does the wall let the field out (a radiation wall or a PML)?
    pub fn is_open(self) -> bool {
        matches!(self, Wall::Radiation | Wall::Pml(_))
    }

    /// The PML's thickness (0 for other walls).
    pub fn pml(self) -> f64 {
        match self {
            Wall::Pml(d) => d,
            _ => 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Quasi-TEM line mode, driven on conductor `signal` against all others.
    Tem { signal: u32 },
    /// Odd (differential) quasi-TEM mode of a pair: `plus` at +½ V,
    /// `minus` at −½ V; Z0 is then the differential impedance.
    Diff { plus: u32, minus: u32 },
    /// Rectangular waveguide TE10 over the whole port rectangle.
    Te10,
}

/// A wave port: a rectangle on the box face `axis` (`high` side or low).
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub name: String,
    pub axis: usize,
    pub high: bool,
    pub lo: [f64; 2],
    pub hi: [f64; 2],
    pub mode: Mode,
    /// Move the reference plane this far into the model (m).
    pub deembed: f64,
    /// A matched termination only: it absorbs its mode but is not driven
    /// and is left out of S (a cut-out's other nets), so it costs no
    /// solves.
    pub passive: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub lo: [f64; 3],
    pub hi: [f64; 3],
    /// Walls by face: x-, x+, y-, y+, z-, z+.
    pub walls: [Wall; 6],
    pub er: f64,
    pub solids: Vec<Solid>,
    pub sheets: Vec<Sheet>,
    pub ports: Vec<Port>,
    /// Copper loss on the conductors (None: perfect conductor).
    pub copper: Option<Copper>,
    /// Lumped ports (a part's two pads), after the wave ports in S.
    pub lumped: Vec<Lumped>,
    /// The frequency (GHz) the dielectrics' er and tand are given at:
    /// each solve moves them to its own frequency by the Djordjevic-Sarkar
    /// model (`dielectric.rs`), as a laminate's datasheet values. None:
    /// the same at every frequency.
    pub spec_ghz: Option<f64>,
}

/// A lumped port: a rectangle in the plane `axis` = `z` between two
/// conductors, its current along `dir` (0 or 1: the first or second of the
/// plane's other two axes, in increasing order), referenced to `r` ohms.
/// `lo` and `hi` are in those two axes too. The voltage is the field across
/// it, positive at its high end. `axis` 2 is a port flat on a layer (x, y
/// in plane); 0 or 1 a port standing up, as at a board's edge between a
/// trace and its ground.
#[derive(Clone, Debug, PartialEq)]
pub struct Lumped {
    pub name: String,
    pub axis: usize,
    pub z: f64,
    pub lo: [f64; 2],
    pub hi: [f64; 2],
    pub dir: usize,
    pub r: f64,
    /// A chip resistor: its film conducts wherever the field is along it,
    /// and takes power from a wave that passes between its ends.
    pub film: bool,
}

impl Model {
    /// Both halves of a model split at a symmetry plane, to look at (its
    /// lumped ports too: not a model to solve). Copper and boards that end
    /// at the plane go on through it.
    pub fn whole(&self) -> Model {
        let mut m = self.clone();
        for a in 0..3 {
            let low = m.walls[2 * a] == Wall::Magnetic;
            if !low && m.walls[2 * a + 1] != Wall::Magnetic {
                continue;
            }
            let w = if low { m.lo[a] } else { m.hi[a] };
            let far = |x: f64| 2.0 * w - x;
            let on = |x: f64| (x - w).abs() < 1e-8;
            // Which of a shape's own two coordinates runs along `a`.
            let own = |axis: usize| {
                let (u, v) = others(axis);
                (u == a).then_some(0).or((v == a).then_some(1))
            };
            let mut more = Vec::new();
            for s in &mut m.solids {
                let mut t = s.clone();
                let joined = match (&mut s.shape, &mut t.shape) {
                    (Shape::Box { lo, hi }, Shape::Box { lo: l2, hi: h2 }) => {
                        (l2[a], h2[a]) = (far(hi[a]), far(lo[a]));
                        let touch = on(lo[a]) || on(hi[a]);
                        if touch {
                            (lo[a], hi[a]) = (lo[a].min(l2[a]), hi[a].max(h2[a]));
                        }
                        touch
                    }
                    (
                        Shape::Cyl {
                            axis, c, lo, hi, ..
                        },
                        Shape::Cyl {
                            c: c2,
                            lo: l2,
                            hi: h2,
                            ..
                        },
                    ) => {
                        if *axis == a {
                            (*l2, *h2) = (far(*hi), far(*lo));
                            false
                        } else if let Some(k) = own(*axis) {
                            c2[k] = far(c[k]);
                            on(c[k])
                        } else {
                            false
                        }
                    }
                    (
                        Shape::Prism {
                            axis, poly, lo, hi, ..
                        },
                        Shape::Prism {
                            poly: p2,
                            lo: l2,
                            hi: h2,
                            ..
                        },
                    ) => {
                        if *axis == a {
                            (*l2, *h2) = (far(*hi), far(*lo));
                            let touch = on(*lo) || on(*hi);
                            if touch {
                                (*lo, *hi) = (lo.min(*l2), hi.max(*h2));
                            }
                            touch
                        } else {
                            if let Some(k) = own(*axis) {
                                (p2.iter_mut().zip(&*poly)).for_each(|(q, p)| q[k] = far(p[k]));
                            }
                            false
                        }
                    }
                    (Shape::Loft { axis, rings }, Shape::Loft { rings: r2, .. }) => {
                        if *axis == a {
                            r2.reverse();
                            r2.iter_mut().for_each(|r| r.0 = far(r.0));
                        } else if let Some(k) = own(*axis) {
                            (r2.iter_mut().zip(&*rings))
                                .flat_map(|(q, p)| q.1.iter_mut().zip(&p.1))
                                .for_each(|(q, p)| q[k] = far(p[k]));
                        }
                        false
                    }
                    _ => false,
                };
                if !joined {
                    more.push(t);
                }
            }
            // (Among the dielectrics the order says which wins: the mirrored
            // ones never overlap this half's.)
            m.solids.extend(more);
            let mut more = Vec::new();
            for s in &mut m.sheets {
                let Some(k) = own(s.axis) else {
                    let at = far(s.at);
                    more.push(Sheet { at, ..s.clone() });
                    continue;
                };
                let n = s.poly.len();
                let edge: Vec<usize> = (0..n)
                    .filter(|&i| on(s.poly[i][k]) && on(s.poly[(i + 1) % n][k]))
                    .collect();
                let turn = |p: &[f64; 2]| {
                    let mut q = *p;
                    q[k] = far(q[k]);
                    q
                };
                let holes: Vec<_> = (s.holes.iter())
                    .map(|(p, q, r)| (turn(p), turn(q), *r))
                    .collect();
                if let ([i], None) = (&edge[..], s.disc) {
                    // Round from the edge's end back to its start, then the
                    // mirror image the other way about.
                    let half: Vec<[f64; 2]> = (1..=n).map(|d| s.poly[(i + d) % n]).collect();
                    let back = half
                        .iter()
                        .rev()
                        .skip(1)
                        .take(n.saturating_sub(2))
                        .map(turn);
                    s.poly = half.iter().copied().chain(back).collect();
                    s.holes.extend(holes);
                } else {
                    let disc = s.disc.map(|(c, r)| (turn(&c), r));
                    if s.disc.is_some_and(|(c, _)| on(c[k])) {
                        continue;
                    }
                    more.push(Sheet {
                        poly: s.poly.iter().map(turn).collect(),
                        holes,
                        disc,
                        ..s.clone()
                    });
                }
            }
            m.sheets.extend(more);
            for p in &mut m.ports {
                if let Some(k) = own(p.axis) {
                    let (l, h) = (far(p.hi[k]), far(p.lo[k]));
                    if on(p.lo[k]) || on(p.hi[k]) {
                        (p.lo[k], p.hi[k]) = (p.lo[k].min(l), p.hi[k].max(h));
                    }
                }
            }
            for p in &mut m.lumped {
                if let Some(k) = own(p.axis) {
                    let (l, h) = (far(p.hi[k]), far(p.lo[k]));
                    if on(p.lo[k]) || on(p.hi[k]) {
                        (p.lo[k], p.hi[k]) = (p.lo[k].min(l), p.hi[k].max(h));
                    }
                }
            }
            if low {
                m.lo[a] = far(m.hi[a]);
                m.walls[2 * a] = m.walls[2 * a + 1];
            } else {
                m.hi[a] = far(m.lo[a]);
                m.walls[2 * a + 1] = m.walls[2 * a];
            }
        }
        m
    }
}

impl Lumped {
    /// The share of its resistor kept as a local sheet. Of a film nearly
    /// all: the field of two lines alike points opposite ways at its two
    /// ends, nothing on average, and heats it all the same.
    fn sheet(&self) -> f64 {
        if self.film {
            0.99
        } else {
            LUMPED_SHEET
        }
    }

    /// The global axis the current runs along.
    pub fn current_axis(&self) -> usize {
        let (u, w) = others(self.axis);
        if self.dir == 0 {
            u
        } else {
            w
        }
    }

    /// Is `p` on the port's rectangle?
    pub(crate) fn holds(&self, p: [f64; 3], tol: f64) -> bool {
        let (u, w) = others(self.axis);
        (p[self.axis] - self.z).abs() < tol
            && p[u] >= self.lo[0] - tol
            && p[u] <= self.hi[0] + tol
            && p[w] >= self.lo[1] - tol
            && p[w] <= self.hi[1] + tol
    }
}

/// Real copper: skin-effect surface resistance with roughness, added to
/// the lossless solution as the power its surface current dissipates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Copper {
    /// RMS roughness, µm (Hammerstad); 0 smooth.
    pub rough_um: f64,
    /// Conductivity, S/m.
    pub sigma: f64,
    /// Which PEC walls are real copper (a plane the box sits on), by face
    /// as `walls`.
    pub walls: [bool; 6],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    /// Adaptive solution frequency, GHz.
    pub f_adapt: f64,
    /// Sweep frequencies, GHz.
    pub sweep: Vec<f64>,
    pub max_passes: usize,
    pub min_passes: usize,
    pub delta_s: f64,
    /// Share of tetrahedra refined each pass.
    pub refine: f64,
    /// Starting mesh: cells per wavelength (in the densest dielectric).
    pub per_lambda: f64,
    /// When a pass will not fit under `max_unknowns`, refine the field's
    /// worst cells without the ports' own (whose lines alone can triple a
    /// small mesh) instead of stopping on the mesh there is.
    pub fill: bool,
    /// Stop refining past this many unknowns.
    pub max_unknowns: usize,
    /// Renormalise to this impedance (None: each port's own Z0).
    pub z_ref: Option<f64>,
    /// Element order: 1 (Whitney) or 2 (HFSS's default).
    pub order: usize,
    /// Interpolating sweep: solve only enough points that the next one
    /// lands within this of the interpolated S (0: solve every point).
    pub interp_tol: f64,
    /// At most this many solved points in an interpolating sweep.
    pub interp_max: usize,
    /// Linear solver: Some(true) the half-memory iterative one, Some(false)
    /// the direct one, None by size (iterative above 150k unknowns).
    pub iterative: Option<bool>,
    /// Keep the fields of one excitation on a 3D grid (for the 3D view).
    pub fields: Option<FieldAsk>,
    /// The parts' loads on their lumped ports (port index in S, Γ at
    /// `f_adapt` on `z_ref`): the passes converge on S with the parts in
    /// place, as it is read, not on each part port's own S (a 0-ohm
    /// jumper's port can move while the pair's S has settled).
    pub loads: Vec<(usize, c64)>,
    /// More frequencies (GHz) an exported HFSS setup must settle at, for a
    /// filter: at one frequency a coarse mesh that puts the resonances
    /// elsewhere sends all of the wave back pass after pass, and looks
    /// converged.
    pub also: Vec<f64>,
    /// The mesh to start from, made for the model by whoever knows its
    /// shape (`grid_warped`): every edge of copper on its nodes.
    pub start: Option<Mesh>,
    /// Also how S moves with every node of the mesh, at each point solved
    /// (`Solution::slopes`; models of lumped ports alone).
    pub slopes: bool,
}

/// How S moves as the mesh's nodes do: from the fields already solved, for
/// any number of dimensions at once (S is symmetric, so the fields driven
/// from the ports are their own adjoints). Loss in the copper is not in it.
#[derive(Clone, Debug, Default)]
pub struct Slopes {
    /// The last mesh's nodes, metres.
    pub nodes: Vec<[f64; 3]>,
    pub tets: Vec<[u32; 4]>,
    /// GHz, and for each pair of ports q <= p (0 0, 0 1, 1 1, 0 2 ...) the
    /// change of S per metre of each node along x, y and z.
    pub at: Vec<(f64, Vec<Vec<[c64; 3]>>)>,
}

/// Which fields to keep after the solve.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldAsk {
    pub f_ghz: f64,
    /// Excited port (index into the S-parameter ports).
    pub port: usize,
    /// About this many grid points over the box.
    pub points: usize,
    /// All ports driven at once with these incident waves (a coupled
    /// array's steering), in place of `port` alone; empty: `port` only.
    pub weights: Vec<c64>,
    /// Also each port's own far field (every other port matched), on
    /// this angular step (degrees): a coupled array's embedded element
    /// patterns, to steer afterwards with `farfield::combine`.
    pub each: Option<f64>,
    /// Cut planes to keep the fields on as well, for 1 W in
    /// (`Solution::map`): exact at their nodes, not read off the grid.
    pub planes: Vec<PlaneAsk>,
}

/// A cut plane: `axis` = `at`, and its nodes along the other two axes (in
/// increasing axis order, values rising), metres. Past a symmetry plane the
/// other half's fields are given.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaneAsk {
    pub name: String,
    pub axis: usize,
    pub at: f64,
    pub u: Vec<f64>,
    pub v: Vec<f64>,
}

/// E and H phasors (per unit mode at the excited port) on a regular grid
/// over the model box; zero inside conductors.
#[derive(Clone, Debug)]
pub struct FieldGrid {
    pub f_ghz: f64,
    pub port: String,
    /// Grid origin (m), spacing (m) and node counts.
    pub lo: [f64; 3],
    pub h: f64,
    pub n: [usize; 3],
    /// Per node: x, y, z as (re, im).
    pub e: Vec<[f32; 6]>,
    pub hf: Vec<[f32; 6]>,
    /// The current in each level of flat copper, on a finer grid of its own.
    pub sheets: Vec<SheetCurrent>,
    /// The power that drives these fields, both halves of a mirrored model
    /// (W); 0 when not known.
    pub watts: f64,
}

/// The current in the flat copper at one height, both its faces together
/// (a patch carries most of it underneath), for the same drive as the grid
/// it comes with. Both halves of a mirrored model.
#[derive(Clone, Debug)]
pub struct SheetCurrent {
    /// Height (m), the first node, the spacing and the counts in x and y.
    pub at: f64,
    pub lo: [f64; 2],
    pub h: [f64; 2],
    pub n: [usize; 2],
    /// Per node, A/m: x (re, im), y (re, im); row by row, y rising.
    pub j: Vec<[f32; 4]>,
}

impl SheetCurrent {
    /// The current at a point (between the four nodes round it).
    pub fn at(&self, p: [f64; 2]) -> C3 {
        let (mut i, mut f) = ([0usize; 2], [0.0; 2]);
        for a in 0..2 {
            let u = ((p[a] - self.lo[a]) / self.h[a]).clamp(0.0, (self.n[a] - 1) as f64);
            i[a] = (u as usize).min(self.n[a].saturating_sub(2));
            f[a] = u - i[a] as f64;
        }
        let mut s = [0.0f64; 4];
        for k in 0..4 {
            let (x, y) = (k & 1, k >> 1);
            let w =
                (if x == 1 { f[0] } else { 1.0 - f[0] }) * (if y == 1 { f[1] } else { 1.0 - f[1] });
            let v = self.j[(i[1] + y) * self.n[0] + i[0] + x];
            for (s, v) in s.iter_mut().zip(v) {
                *s += w * v as f64;
            }
        }
        [c64::new(s[0], s[1]), c64::new(s[2], s[3]), czero()]
    }
}

impl FieldGrid {
    /// The grid over both halves of a mirrored model (`Model::whole`).
    pub fn whole(&self, model: &Model) -> FieldGrid {
        let mut g = self.clone();
        for a in 0..3 {
            let low = model.walls[2 * a] == Wall::Magnetic;
            if !low && model.walls[2 * a + 1] != Wall::Magnetic {
                continue;
            }
            // On the wall's own nodes the two halves meet.
            let n = g.n;
            let m = 2 * n[a] - 1;
            let mut to = n;
            to[a] = m;
            let mut e = Vec::with_capacity(to[0] * to[1] * to[2]);
            let mut hf = Vec::with_capacity(e.capacity());
            for k in 0..to[2] {
                for j in 0..to[1] {
                    for i in 0..to[0] {
                        let mut q = [i, j, k];
                        let c = n[a] - 1;
                        let far = if low { q[a] < c } else { q[a] > c };
                        q[a] = match (low, far) {
                            (true, true) => c - q[a],
                            (true, false) => q[a] - c,
                            (false, true) => 2 * c - q[a],
                            (false, false) => q[a],
                        };
                        let ix = (q[2] * n[1] + q[1]) * n[0] + q[0];
                        let (mut x, mut y) = (g.e[ix], g.hf[ix]);
                        if far {
                            for b in 0..3 {
                                let v = if b == a { &mut x } else { &mut y };
                                v[2 * b] = -v[2 * b];
                                v[2 * b + 1] = -v[2 * b + 1];
                            }
                        }
                        e.push(x);
                        hf.push(y);
                    }
                }
            }
            if low {
                g.lo[a] -= (n[a] - 1) as f64 * g.h;
            }
            g.n = to;
            g.e = e;
            g.hf = hf;
        }
        g
    }
}

pub type C3 = [c64; 3];

impl FieldGrid {
    /// E and H at a point (trilinear between the nodes).
    pub fn at(&self, p: [f64; 3]) -> (C3, C3) {
        let mut ix = [0usize; 3];
        let mut fr = [0.0; 3];
        for a in 0..3 {
            let u = ((p[a] - self.lo[a]) / self.h).clamp(0.0, (self.n[a] - 1) as f64);
            let i = (u.floor() as usize).min(self.n[a].saturating_sub(2));
            ix[a] = i;
            fr[a] = u - i as f64;
        }
        let mut e = [czero(); 3];
        let mut h = [czero(); 3];
        for k in 0..8 {
            let d = [k & 1, (k >> 1) & 1, (k >> 2) & 1];
            let mut w = 1.0;
            let mut id = [0; 3];
            for a in 0..3 {
                w *= if d[a] == 1 { fr[a] } else { 1.0 - fr[a] };
                id[a] = (ix[a] + d[a]).min(self.n[a] - 1);
            }
            if w == 0.0 {
                continue;
            }
            let j = (id[2] * self.n[1] + id[1]) * self.n[0] + id[0];
            for a in 0..3 {
                e[a] += c64::new(self.e[j][2 * a] as f64, self.e[j][2 * a + 1] as f64) * w;
                h[a] += c64::new(self.hf[j][2 * a] as f64, self.hf[j][2 * a + 1] as f64) * w;
            }
        }
        (e, h)
    }
}

/// Samples one solution on a regular grid over the model box.
fn field_grid(
    model: &Model,
    mesh: &Mesh,
    asm: &Assembled,
    sol: &[c64],
    ask: &FieldAsk,
    port: String,
) -> FieldGrid {
    let len: Vec<f64> = (0..3).map(|a| model.hi[a] - model.lo[a]).collect();
    let vol = len[0] * len[1] * len[2];
    let h = (vol / ask.points.max(1000) as f64).cbrt();
    let n = [0, 1, 2].map(|a| ((len[a] / h).ceil() as usize + 1).max(2));
    let total = n[0] * n[1] * n[2];
    let mut e = vec![[0f32; 6]; total];
    let mut hf = vec![[0f32; 6]; total];
    let w = 2.0 * std::f64::consts::PI * ask.f_ghz * 1e9;
    let mu0 = 4.0e-7 * std::f64::consts::PI;
    // H = curl E / (-j w mu0).
    let to_h = c64::new(0.0, 1.0 / (w * mu0));
    let mut b = Vec::new();
    for (ti, t) in asm.tets.iter().enumerate() {
        if asm.dof[ti].iter().all(|x| x.is_none()) {
            continue;
        }
        let pts = tet_nodes(mesh, t);
        let geo = tet_geo(pts);
        let mut lo = [f64::MAX; 3];
        let mut hi = [f64::MIN; 3];
        for p in &pts {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
        let r = [0, 1, 2].map(|a| {
            let i0 = ((lo[a] - model.lo[a]) / h).ceil().max(0.0) as usize;
            let i1 = (((hi[a] - model.lo[a]) / h).floor().max(-1.0) + 1.0) as usize;
            (i0, i1.min(n[a]))
        });
        for k in r[2].0..r[2].1 {
            for j in r[1].0..r[1].1 {
                for i in r[0].0..r[0].1 {
                    let p = [
                        model.lo[0] + i as f64 * h,
                        model.lo[1] + j as f64 * h,
                        model.lo[2] + k as f64 * h,
                    ];
                    let mut l = [0.0; 4];
                    let mut inside = true;
                    for m in 0..4 {
                        l[m] = dot(geo.g[m], sub(p, pts[(m + 1) % 4]));
                        if l[m] < -1e-9 {
                            inside = false;
                            break;
                        }
                    }
                    if !inside {
                        continue;
                    }
                    let (ev, cv) = field_at(asm, &geo, ti, sol, &l, &mut b);
                    let ix = (k * n[1] + j) * n[0] + i;
                    for a in 0..3 {
                        let hv = cv[a] * to_h;
                        e[ix][2 * a] = ev[a].re as f32;
                        e[ix][2 * a + 1] = ev[a].im as f32;
                        hf[ix][2 * a] = hv.re as f32;
                        hf[ix][2 * a + 1] = hv.im as f32;
                    }
                }
            }
        }
    }
    FieldGrid {
        f_ghz: ask.f_ghz,
        port,
        lo: model.lo,
        h,
        n,
        e,
        hf,
        sheets: Vec::new(),
        watts: 0.0,
    }
}

/// The current of one solution in every level of flat copper: what the
/// field along it jumps by from one face to the other.
fn sheet_currents(
    model: &Model,
    mesh: &Mesh,
    asm: &Assembled,
    sol: &[c64],
    ask: &FieldAsk,
) -> Vec<SheetCurrent> {
    // A few microns off the copper: the first elements' own field.
    const OFF: f64 = 5e-6;
    let mut levels: Vec<(f64, [f64; 4])> = Vec::new();
    for s in model.sheets.iter().filter(|s| s.axis == 2) {
        let b = match s.disc {
            Some((c, r)) => [c[0] - r, c[1] - r, c[0] + r, c[1] + r],
            None => s
                .poly
                .iter()
                .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                    [
                        b[0].min(p[0]),
                        b[1].min(p[1]),
                        b[2].max(p[0]),
                        b[3].max(p[1]),
                    ]
                }),
        };
        if b[2] <= b[0] || b[3] <= b[1] {
            continue;
        }
        match levels.iter_mut().find(|l| (l.0 - s.at).abs() < 1e-7) {
            Some(l) => {
                for a in 0..2 {
                    l.1[a] = l.1[a].min(b[a]);
                    l.1[a + 2] = l.1[a + 2].max(b[a + 2]);
                }
            }
            None => levels.push((s.at, b)),
        }
    }
    let mut out = Vec::new();
    for (z, mut b) in levels {
        for a in 0..2 {
            if model.walls[2 * a] == Wall::Magnetic {
                b[a] = 2.0 * model.lo[a] - b[a + 2];
            } else if model.walls[2 * a + 1] == Wall::Magnetic {
                b[a + 2] = 2.0 * model.hi[a] - b[a];
            }
        }
        let len = [b[2] - b[0], b[3] - b[1]];
        let step = len[0].max(len[1]) / 400.0;
        let n = len.map(|l| ((l / step).ceil() as usize + 1).max(2));
        let h = [len[0] / (n[0] - 1) as f64, len[1] / (n[1] - 1) as f64];
        let line = |a: usize| {
            (0..n[a])
                .map(|i| b[a] + i as f64 * h[a])
                .collect::<Vec<_>>()
        };
        let plane = |d: f64| PlaneAsk {
            name: String::new(),
            axis: 2,
            at: z + d,
            u: line(0),
            v: line(1),
        };
        let two = FieldAsk {
            planes: vec![plane(OFF), plane(-OFF)],
            ..ask.clone()
        };
        // (Power 1 and no mirror: as the solution stands.)
        let mirrored = (0..3)
            .filter(|&a| {
                model.walls[2 * a] == Wall::Magnetic || model.walls[2 * a + 1] == Wall::Magnetic
            })
            .count();
        let m = plane_map(model, mesh, asm, sol, &two, 0.5f64.powi(mirrored as i32));
        let (up, down) = (&m.planes[0], &m.planes[1]);
        // z x (H over - H under); no field on a side that is all metal.
        let at = |p: &crate::emfield::Plane, a: usize, i: usize| {
            p.h[a][i].map(|v| if v.is_finite() { v } else { 0.0 })
        };
        let mut j = Vec::with_capacity(n[0] * n[1]);
        for y in 0..n[1] {
            for x in 0..n[0] {
                let i = (n[1] - 1 - y) * n[0] + x;
                let (hx, gx) = (at(up, 0, i), at(down, 0, i));
                let (hy, gy) = (at(up, 1, i), at(down, 1, i));
                j.push([gy[0] - hy[0], gy[1] - hy[1], hx[0] - gx[0], hx[1] - gx[1]]);
            }
        }
        out.push(SheetCurrent {
            at: z,
            lo: [b[0], b[1]],
            h,
            n,
            j,
        });
    }
    out
}

/// Samples one solution on the cut planes asked for. `watts`: the power the
/// solution's incident waves carry into the model; the map is for 1 W into
/// the whole of it, the mirrored half included.
fn plane_map(
    model: &Model,
    mesh: &Mesh,
    asm: &Assembled,
    sol: &[c64],
    ask: &FieldAsk,
    watts: f64,
) -> crate::emfield::FieldMap {
    use crate::fieldmap;
    let w = 2.0 * std::f64::consts::PI * ask.f_ghz * 1e9;
    let to_h = c64::new(0.0, 1.0 / (w * 4.0e-7 * std::f64::consts::PI));
    // The symmetry plane across an axis: where it is.
    let mirror = |a: usize| {
        if model.walls[2 * a] == Wall::Magnetic {
            Some(model.lo[a])
        } else if model.walls[2 * a + 1] == Wall::Magnetic {
            Some(model.hi[a])
        } else {
            None
        }
    };
    let whole = watts * 2f64.powi((0..3).filter(|&a| mirror(a).is_some()).count() as i32);
    let scale = 1.0 / whole.max(1e-300).sqrt();
    // Where a coordinate lies in the model, and whether across a plane.
    let fold = |a: usize, x: f64| -> (f64, bool) {
        match mirror(a) {
            Some(m) if x < model.lo[a] - 1e-9 || x > model.hi[a] + 1e-9 => (2.0 * m - x, true),
            _ => (x, false),
        }
    };
    let mut b = Vec::new();
    let mut planes = Vec::new();
    let mut outlines = Vec::new();
    for q in &ask.planes {
        let (cu, cv) = others(q.axis);
        let (at, at_far) = fold(q.axis, q.at);
        let mut out = fieldmap::blank(q);
        let (nu, nv) = (q.u.len(), q.v.len());
        // The nodes along each axis by where they lie in the model.
        let sorted = |a: usize, n: &[f64]| {
            let mut s: Vec<(f64, usize, bool)> = (n.iter().enumerate())
                .map(|(i, &x)| {
                    let (x, far) = fold(a, x);
                    (x, i, far)
                })
                .collect();
            s.sort_by(|a, b| a.0.total_cmp(&b.0));
            s
        };
        let (us, vs) = (sorted(cu, &q.u), sorted(cv, &q.v));
        let range = |s: &[(f64, usize, bool)], lo: f64, hi: f64| {
            s.partition_point(|x| x.0 < lo - 1e-10)..s.partition_point(|x| x.0 <= hi + 1e-10)
        };
        for (ti, t) in asm.tets.iter().enumerate() {
            let pts = tet_nodes(mesh, t);
            let ext = |a: usize| {
                pts.iter()
                    .fold((f64::MAX, f64::MIN), |r, p| (r.0.min(p[a]), r.1.max(p[a])))
            };
            let (l, h) = ext(q.axis);
            if at < l - 1e-10 || at > h + 1e-10 || asm.dof[ti].iter().all(|x| x.is_none()) {
                continue;
            }
            let (ul, uh) = ext(cu);
            let ur = range(&us, ul, uh);
            if ur.is_empty() {
                continue;
            }
            let (vl, vh) = ext(cv);
            let vr = range(&vs, vl, vh);
            let geo = tet_geo(pts);
            for &(v, j, vf) in &vs[vr] {
                for &(u, i, uf) in &us[ur.clone()] {
                    let mut p = [0.0; 3];
                    p[q.axis] = at;
                    p[cu] = u;
                    p[cv] = v;
                    let l: [f64; 4] =
                        std::array::from_fn(|m| dot(geo.g[m], sub(p, pts[(m + 1) % 4])));
                    if l.iter().any(|&x| x < -1e-9) {
                        continue;
                    }
                    let (ev, curl) = field_at(asm, &geo, ti, sol, &l, &mut b);
                    // Across a magnetic wall: E keeps its part along the
                    // wall and turns the part across it, H the other way.
                    let mut far = [false; 3];
                    far[q.axis] = at_far;
                    far[cu] = uf;
                    far[cv] = vf;
                    let odd = far.iter().filter(|&&f| f).count() % 2 == 1;
                    let n = (nv - 1 - j) * nu + i;
                    for a in 0..3 {
                        let es = if far[a] { -scale } else { scale };
                        let hs = if odd { -es } else { es };
                        let hv = curl[a] * to_h * hs;
                        out.e[a][n] = [(ev[a].re * es) as f32, (ev[a].im * es) as f32];
                        out.h[a][n] = [hv.re as f32, hv.im as f32];
                    }
                }
            }
        }
        for (j, &v) in q.v.iter().enumerate() {
            for (i, &u) in q.u.iter().enumerate() {
                let mut p = [0.0; 3];
                p[q.axis] = at;
                p[cu] = fold(cu, u).0;
                p[cv] = fold(cv, v).0;
                let n = (nv - 1 - j) * nu + i;
                out.er[n] = model.eps_at(p).re as f32;
                let near = |s: &&Sheet| {
                    s.axis == q.axis && s.net != 0 && (0.0..=0.15e-3).contains(&(at - s.at))
                };
                let in_metal = (model.solids.iter())
                    .rev()
                    .find(|s| inside(&s.shape, p, 0.0))
                    .is_some_and(|s| matches!(s.fill, Fill::Pec { .. }));
                out.metal[n] = in_metal
                    || model.sheets.iter().filter(near).any(|s| {
                        let mut on = p;
                        on[q.axis] = s.at;
                        on_sheet(s, on, 1e-9)
                    });
            }
        }
        outlines.push(fieldmap::outlines(model, q));
        planes.push(out);
    }
    crate::emfield::FieldMap {
        f_ghz: ask.f_ghz,
        title: "Trace".into(),
        planes,
        outlines,
        reference: None,
    }
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            f_adapt: 10.0,
            sweep: Vec::new(),
            max_passes: 10,
            min_passes: 2,
            delta_s: 0.02,
            refine: 0.3,
            per_lambda: 6.0,
            fill: false,
            max_unknowns: 650_000,
            z_ref: Some(50.0),
            order: 2,
            interp_tol: 0.005,
            interp_max: 20,
            iterative: None,
            fields: None,
            loads: Vec::new(),
            also: Vec::new(),
            start: None,
            slopes: false,
        }
    }
}

/// One adaptive pass.
#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    pub tets: usize,
    pub unknowns: usize,
    /// Largest change of any S-parameter from the pass before (None: first).
    pub delta_s: Option<f64>,
    pub s: Vec<c64>,
    pub seconds: f64,
}

/// A port's mode at one frequency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortInfo {
    /// Characteristic (TEM) or wave (TE10) impedance, Ω.
    pub z0: f64,
    pub eeff: f64,
    /// Propagation constant, rad/m.
    pub beta: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Solution {
    pub ports: Vec<String>,
    pub passes: Vec<Pass>,
    pub converged: bool,
    /// Pieces of metal too small for the first mesh, left out of it.
    pub missed: usize,
    /// GHz.
    pub f: Vec<f64>,
    /// Per frequency, S row by row.
    pub s: Vec<Vec<c64>>,
    /// The frequencies actually solved (the rest are interpolated).
    pub solved: Vec<f64>,
    pub info: Vec<Vec<PortInfo>>,
    pub z_ref: Option<f64>,
    pub tets: usize,
    pub unknowns: usize,
    /// The fields asked for in the setup.
    pub fields: Option<FieldGrid>,
    /// The fields on the cut planes asked for, for 1 W in.
    pub map: Option<crate::emfield::FieldMap>,
    /// Each port's own far field, when asked (`FieldAsk::each`).
    pub embedded: Vec<crate::farfield::FarField>,
    /// When asked (`Setup::slopes`).
    pub slopes: Option<Slopes>,
}

impl Solution {
    /// S-parameters from elsewhere (a file), as a solution without its mesh.
    pub fn from_s(ports: Vec<String>, f: Vec<f64>, s: Vec<Vec<c64>>) -> Solution {
        Solution {
            ports,
            solved: f.clone(),
            f,
            s,
            converged: true,
            missed: 0,
            passes: Vec::new(),
            info: Vec::new(),
            z_ref: Some(50.0),
            tets: 0,
            unknowns: 0,
            fields: None,
            map: None,
            embedded: Vec::new(),
            slopes: None,
        }
    }
}

/// A resonance as a port sees it.
#[derive(Clone, Copy, Debug)]
pub struct Resonance {
    /// GHz.
    pub f: f64,
    /// The coupling coefficient: under 1 too weak, over 1 too strong.
    pub coupling: f64,
    /// Unloaded Q.
    pub q: f64,
}

/// The three unknowns that fit `rows` best.
fn least3(rows: &[([c64; 3], c64)]) -> Option<[c64; 3]> {
    let zero = c64::new(0.0, 0.0);
    let mut m = [[zero; 4]; 3];
    for (r, y) in rows {
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += r[i].conj() * r[j];
            }
            m[i][3] += r[i].conj() * y;
        }
    }
    for i in 0..3 {
        let p = (i..3).max_by(|&a, &b| m[a][i].norm().total_cmp(&m[b][i].norm()))?;
        m.swap(i, p);
        if m[i][i].norm() < 1e-14 {
            return None;
        }
        let top = m[i];
        for (j, row) in m.iter_mut().enumerate() {
            if j != i {
                let k = row[i] / top[i];
                for (v, t) in row.iter_mut().zip(&top) {
                    *v -= k * t;
                }
            }
        }
    }
    Some([0, 1, 2].map(|i| m[i][3] / m[i][i]))
}

impl Solution {
    pub fn n(&self) -> usize {
        self.ports.len()
    }
    /// The deepest |S(port, port)| over the sweep, in GHz and dB, between
    /// the samples: on a rational curve through the dozen about the lowest
    /// (they lie on the sweep's own curve; the points it was solved at are
    /// seldom among them, so asking for those gave the sample itself).
    pub fn dip(&self, port: usize) -> Option<(f64, f64)> {
        let n = self.n();
        let k = port * n + port;
        let db = |v: f64| 20.0 * v.max(1e-12).log10();
        let (i, best) = self
            .s
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.get(k).map(|v| (i, v.norm())))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        if self.f.len() < 3 {
            return Some((self.f[i], db(best)));
        }
        let near = i.saturating_sub(6)..(i + 7).min(self.f.len());
        let about: Vec<(f64, Vec<c64>, Vec<PortInfo>)> = near
            .map(|j| (self.f[j], vec![self.s[j][k]], Vec::new()))
            .collect();
        let lo = self.f[i.saturating_sub(1)];
        let hi = self.f[(i + 1).min(self.f.len() - 1)];
        let mut out = (self.f[i], best);
        let curve = Interp::new(&about);
        for j in 0..=400 {
            let f = lo + (hi - lo) * j as f64 / 400.0;
            let v = curve.at(f)[0].norm();
            if v < out.1 {
                out = (f, v);
            }
        }
        Some((out.0, db(out.1)))
    }

    /// The resonance about the dip of a port: how strongly the port couples
    /// to it (1 is a perfect match) and its unloaded Q. A null's depth in
    /// dB swings with the last hundredth of S; these do not, so they are
    /// what to compare between solvers. None where the curve is not one
    /// resonance's circle.
    pub fn resonance(&self, port: usize) -> Option<Resonance> {
        let k = port * self.n() + port;
        let (mut f0, _) = self.dip(port)?;
        let pts: Vec<(f64, c64)> = (self.f.iter().zip(&self.s))
            .filter_map(|(f, s)| Some((*f, *s.get(k)?)))
            .collect();
        // Half the dip and up on either side, as far as it goes on rising.
        let i0 = (0..pts.len())
            .min_by(|&a, &b| (pts[a].0 - f0).abs().total_cmp(&(pts[b].0 - f0).abs()))?;
        let up = |mut r: Box<dyn Iterator<Item = usize>>| {
            let (mut end, mut was) = (i0, 0.0);
            r.find(|&i| {
                let v = pts[i].1.norm();
                let out = v > 0.75 || v < was - 0.02;
                if !out {
                    (end, was) = (i, v);
                }
                out
            });
            end
        };
        let hi = up(Box::new(i0 + 1..pts.len()));
        let lo = up(Box::new((0..i0).rev()));
        let near = &pts[lo..=hi];
        if near.len() < 5 {
            return None;
        }
        // S = (a t + b) / (c t + 1), t = 2 (f - f0) / f0 (Kajfez), seen
        // through a feed line of `turn` radians there and back at f0.
        let fit = |f0: f64, turn: f64| {
            let rows: Vec<([c64; 3], c64)> = (near.iter())
                .map(|&(f, s)| {
                    let t = 2.0 * (f - f0) / f0;
                    let s = s * c64::from_polar(1.0, turn * t / 2.0);
                    ([c64::new(t, 0.0), c64::new(1.0, 0.0), -s * t], s)
                })
                .collect();
            let [a, b, c] = least3(&rows)?;
            let off = |([t, _, _], s): &([c64; 3], c64)| ((a * t + b) / (c * t + 1.0) - s).norm();
            let worst = rows.iter().map(off).fold(0.0, f64::max);
            Some((worst, [a, b, c]))
        };
        let mut out = None;
        for _ in 0..3 {
            // The line and the resonance trade against each other: many
            // lines fit nearly as well. A port reflects all of it off
            // resonance, so of those the one whose circle starts on |S| = 1.
            let scan: Vec<(f64, f64, f64)> = (0..=100)
                .map(|k| -4.0 + 0.2 * k as f64)
                .filter_map(|t| fit(f0, t).map(|(w, x)| (t, w, (x[0] / x[2]).norm())))
                .collect();
            let least = scan.iter().map(|r| r.1).fold(f64::MAX, f64::min);
            let turn = (scan.windows(2))
                .filter(|w| w[0].1 < 1.5 * least + 0.02)
                .filter(|w| (w[0].2 < 1.0) != (w[1].2 < 1.0))
                .map(|w| w[0].0 + 0.2 * (1.0 - w[0].2) / (w[1].2 - w[0].2))
                .min_by(|a, b| a.abs().total_cmp(&b.abs()))?;
            let (worst, [a, b, c]) = fit(f0, turn)?;
            let ql = c.im;
            if ql <= 0.0 || !ql.is_finite() || worst > 0.06 {
                return None;
            }
            // Where c t + 1 is smallest it rings.
            let shift = -c.re / c.norm_sqr();
            let at = (a * shift + b) / (c * shift + 1.0);
            let d = (at - a / c).norm();
            if d >= 1.98 {
                return None;
            }
            let coupling = d / (2.0 - d);
            f0 *= 1.0 + shift / 2.0;
            out = Some(Resonance {
                f: f0,
                coupling,
                q: ql * (1.0 + coupling),
            });
        }
        out
    }

    /// Between what depths (dB, the shallow one first) the dip lies if S is
    /// off by as much as the last pass still changed it. The deep one is
    /// None when it may be a null.
    pub fn dip_range(&self, port: usize) -> Option<(f64, Option<f64>)> {
        let off = self.passes.last()?.delta_s?;
        let v = 10f64.powf(self.dip(port)?.1 / 20.0);
        let db = |v: f64| 20.0 * v.log10();
        Some((db((v + off).min(1.0)), (v > off).then(|| db(v - off))))
    }

    /// The above in words, to follow the dip's own.
    pub fn dip_words(&self, port: usize) -> String {
        let mut out = String::new();
        if let Some((up, down)) = self.dip_range(port) {
            let deep = down.map_or("a full null".to_string(), |d| format!("{d:.1} dB"));
            out += &format!("Depth good to: {up:.1} dB to {deep} (the last pass moved S by ");
            let off = self.passes.last().and_then(|p| p.delta_s).unwrap_or(0.0);
            out += &format!("{off:.3})");
        }
        if let Some(r) = self.resonance(port) {
            if !out.is_empty() {
                out += ". ";
            }
            let how = match r.coupling {
                c if (0.95..=1.05).contains(&c) => "matched",
                c if c < 1.0 => "under-coupled",
                _ => "over-coupled",
            };
            out += &format!(
                "Coupling about {:.2} ({how}; 1 is a perfect match), unloaded Q {:.0}",
                r.coupling, r.q
            );
        }
        out
    }

    /// Touchstone (RI) text.
    pub fn touchstone(&self) -> String {
        use std::fmt::Write;
        let n = self.n();
        let z = self
            .z_ref
            .unwrap_or_else(|| self.info.first().map(|i| i[0].z0).unwrap_or(50.0));
        let mut o = String::new();
        let _ = writeln!(
            o,
            "! Trace 3D FEM, {} tetrahedra, {} unknowns",
            self.tets, self.unknowns
        );
        for (i, p) in self.ports.iter().enumerate() {
            let zi = self.info.first().map(|v| v[i].z0).unwrap_or(0.0);
            let _ = writeln!(o, "! port {} {} Z0 {:.2} ohm", i + 1, p, zi);
        }
        let _ = writeln!(o, "# GHz S RI R {}", z);
        for (k, f) in self.f.iter().enumerate() {
            let _ = write!(o, "{}", f);
            // Touchstone 2-port order is S11 S21 S12 S22 (column first).
            let order: Vec<(usize, usize)> = if n == 2 {
                vec![(0, 0), (1, 0), (0, 1), (1, 1)]
            } else {
                (0..n).flat_map(|r| (0..n).map(move |c| (r, c))).collect()
            };
            for (r, c) in order {
                let s = self.s[k][r * n + c];
                let _ = write!(o, " {:.6e} {:.6e}", s.re, s.im);
            }
            o.push('\n');
        }
        o
    }
}

// ---------------------------------------------------------------- mesh

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh {
    pub nodes: Vec<[f64; 3]>,
    pub tets: Vec<[u32; 4]>,
    /// The starting mesh ran out of room before it reached the driven
    /// nets' copper everywhere (a board cut-out with too few unknowns).
    pub short: bool,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn scale(a: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// Grid lines along one axis: every break, with gaps cut to at most `h`
/// and neighbours growing by at most 1.5x.
fn axis_lines(mut br: Vec<f64>, h: f64, tol: f64) -> Vec<f64> {
    br.sort_by(|a, b| a.partial_cmp(b).unwrap());
    br.dedup_by(|a, b| (*a - *b).abs() < tol);
    let mut out = vec![br[0]];
    for w in br.windows(2) {
        let n = ((w[1] - w[0]) / h).ceil().max(1.0) as usize;
        for k in 1..=n {
            out.push(w[0] + (w[1] - w[0]) * k as f64 / n as f64);
        }
    }
    // Grade: split any gap more than 3x a neighbour.
    loop {
        let mut changed = false;
        let mut next = vec![out[0]];
        for i in 0..out.len() - 1 {
            let g = out[i + 1] - out[i];
            let lft = if i > 0 { out[i] - out[i - 1] } else { g };
            let rgt = if i + 2 < out.len() {
                out[i + 2] - out[i + 1]
            } else {
                g
            };
            if g > GRADE * lft.min(rgt) * 1.0001 {
                next.push(out[i] + g / 2.0);
                changed = true;
            }
            next.push(out[i + 1]);
        }
        out = next;
        if !changed {
            break;
        }
    }
    out
}

/// The hard lines, plus the soft ones further than `d` from any line
/// kept so far (hard lines win).
fn merge_lines(hard: &[f64], soft: &[f64], d: f64) -> Vec<f64> {
    let mut all: Vec<(f64, bool)> = hard
        .iter()
        .map(|&x| (x, true))
        .chain(soft.iter().map(|&x| (x, false)))
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut out: Vec<(f64, bool)> = Vec::new();
    for (x, h) in all {
        if h {
            while out.last().is_some_and(|&(y, hy)| !hy && x - y < d) {
                out.pop();
            }
            if out.last().is_some_and(|&(y, _)| x - y < d * 1e-6) {
                out.pop();
            }
            out.push((x, true));
        } else if out.last().is_none_or(|&(y, _)| x - y >= d) {
            out.push((x, false));
        }
    }
    out.into_iter().map(|p| p.0).collect()
}

impl Model {
    /// The model with its dielectrics moved to `f_ghz` (wideband, when
    /// `spec_ghz` is set); `spec_ghz` becomes `f_ghz`, so moving it again
    /// to the same frequency changes nothing.
    pub fn at_freq(&self, f_ghz: f64) -> std::borrow::Cow<'_, Model> {
        let Some(spec) = self
            .spec_ghz
            .filter(|s| *s > 0.0 && (s - f_ghz).abs() > 1e-12)
        else {
            return std::borrow::Cow::Borrowed(self);
        };
        let mut m = self.clone();
        let mv = |er: f64, tand: f64| {
            if er > 1.0 && tand > 0.0 {
                crate::dielectric::at(er, tand, spec, f_ghz * 1e9)
            } else {
                (er, tand)
            }
        };
        for s in &mut m.solids {
            if let Fill::Dielectric { er, tand } = &mut s.fill {
                (*er, *tand) = mv(*er, *tand);
            }
        }
        m.er = mv(m.er, 0.0).0;
        m.spec_ghz = Some(f_ghz);
        std::borrow::Cow::Owned(m)
    }

    /// Moves every radiation wall without a wave port on it in by `shrink`
    /// (m), then, for `pml` > 0, puts a PML that thick outside it (the box
    /// grows by it), backed by conductor.
    pub fn absorb(&mut self, shrink: f64, pml: f64) {
        for f in 0..6 {
            let port_face = self.ports.iter().any(|p| 2 * p.axis + p.high as usize == f);
            if self.walls[f] != Wall::Radiation || port_face {
                continue;
            }
            let (a, out) = (f / 2, if f % 2 == 0 { -1.0 } else { 1.0 });
            let at = if f % 2 == 0 {
                &mut self.lo[a]
            } else {
                &mut self.hi[a]
            };
            *at += out * (pml - shrink);
            if pml > 0.0 {
                self.walls[f] = Wall::Pml(pml);
            }
        }
    }

    /// Copies of this model at each offset (x, y in m), one model: the
    /// solids, sheets and lumped ports repeated (ports renamed P1, P2, ...
    /// in the offsets' order), the box the union of the copies' boxes.
    /// For an array's coupling; wave ports cannot be copied.
    pub fn tiled(&self, at: &[(f64, f64)]) -> Result<Model, String> {
        if !self.ports.is_empty() {
            return Err(
                "an array is copied with lumped ports only (this model has wave ports)".into(),
            );
        }
        let shift3 = |p: [f64; 3], d: [f64; 3]| [p[0] + d[0], p[1] + d[1], p[2] + d[2]];
        // The two in-plane offsets of a plane normal to `axis`.
        let shift2 = |axis: usize, p: [f64; 2], d: [f64; 3]| {
            let (u, v) = others(axis);
            [p[0] + d[u], p[1] + d[v]]
        };
        let mut m = Model {
            solids: Vec::new(),
            sheets: Vec::new(),
            lumped: Vec::new(),
            ..self.clone()
        };
        let mut n = 0;
        for (k, &(x, y)) in at.iter().enumerate() {
            let d = [x, y, 0.0];
            let (lo, hi) = (shift3(self.lo, d), shift3(self.hi, d));
            for a in 0..3 {
                m.lo[a] = if k == 0 { lo[a] } else { m.lo[a].min(lo[a]) };
                m.hi[a] = if k == 0 { hi[a] } else { m.hi[a].max(hi[a]) };
            }
            for s in &self.solids {
                let shape = match s.shape {
                    Shape::Box { lo, hi } => Shape::Box {
                        lo: shift3(lo, d),
                        hi: shift3(hi, d),
                    },
                    Shape::Cyl { axis, c, r, lo, hi } => Shape::Cyl {
                        axis,
                        c: shift2(axis, c, d),
                        r,
                        lo: lo + d[axis],
                        hi: hi + d[axis],
                    },
                    Shape::Prism {
                        axis,
                        ref poly,
                        lo,
                        hi,
                    } => Shape::Prism {
                        axis,
                        poly: poly.iter().map(|p| shift2(axis, *p, d)).collect(),
                        lo: lo + d[axis],
                        hi: hi + d[axis],
                    },
                    Shape::Loft { axis, ref rings } => Shape::Loft {
                        axis,
                        rings: (rings.iter())
                            .map(|(z, r)| {
                                let r = r.iter().map(|p| shift2(axis, *p, d)).collect();
                                (z + d[axis], r)
                            })
                            .collect(),
                    },
                };
                m.solids.push(Solid {
                    shape,
                    fill: s.fill,
                });
            }
            for s in &self.sheets {
                let mv = |p: [f64; 2]| shift2(s.axis, p, d);
                m.sheets.push(Sheet {
                    axis: s.axis,
                    at: s.at + d[s.axis],
                    poly: s.poly.iter().map(|&p| mv(p)).collect(),
                    holes: s.holes.iter().map(|&(a, b, r)| (mv(a), mv(b), r)).collect(),
                    disc: s.disc.map(|(c, r)| (mv(c), r)),
                    net: s.net,
                });
            }
            for l in &self.lumped {
                n += 1;
                m.lumped.push(Lumped {
                    film: l.film,
                    name: format!("P{n}"),
                    z: l.z + d[l.axis],
                    lo: shift2(l.axis, l.lo, d),
                    hi: shift2(l.axis, l.hi, d),
                    ..l.clone()
                });
            }
        }
        Ok(m)
    }

    fn tol(&self) -> f64 {
        let d = sub(self.hi, self.lo);
        1e-9 * d[0].max(d[1]).max(d[2])
    }

    fn er_max(&self) -> f64 {
        let mut e = self.er;
        for s in &self.solids {
            if let Fill::Dielectric { er, .. } = s.fill {
                e = e.max(er);
            }
        }
        e
    }

    /// The starting mesh: a graded grid through every edge of the model,
    /// cut into tetrahedra. When that would be more than `max_tets`, the
    /// grid lines of small details (pad and hole edges, copper thickness)
    /// are merged until it fits; the box, the layers and the sheets keep
    /// theirs, and adaptive refinement then finds the details again.
    pub fn mesh(&self, f_ghz: f64, per_lambda: f64, per_axis: f64, max_tets: usize) -> Mesh {
        let mut m = self.mesh_grid(f_ghz, per_lambda, per_axis, max_tets, false);
        // Debug: TRACE_FEM_REFINE="x0,y0,z0,x1,y1,z1,h;..." (mm) refines
        // the start mesh in each box to h across the xy plane.
        if let Ok(spec) = std::env::var("TRACE_FEM_REFINE") {
            let feats: Vec<Feature> = spec
                .split(';')
                .filter_map(|b| {
                    let v: Vec<f64> = b
                        .split(',')
                        .map(|x| x.trim().parse::<f64>().ok().map(|x| x * 1e-3))
                        .collect::<Option<_>>()?;
                    (v.len() == 7).then(|| Feature {
                        axis: 2,
                        lo: [v[0], v[1], v[2]],
                        hi: [v[3], v[4], v[5]],
                        h: v[6],
                        poly: None,
                        pri: 0,
                    })
                })
                .collect();
            let fs: Vec<&Feature> = feats.iter().collect();
            let before = m.tets.len();
            m.refine_rounds(&fs, usize::MAX / 2, false);
            eprintln!(
                "  TRACE_FEM_REFINE: {} boxes, {before} -> {} tetrahedra",
                fs.len(),
                m.tets.len()
            );
        }
        if fringe_mode() == Fringe::Local {
            let feats = self.fringe_features();
            let fs: Vec<&Feature> = feats.iter().collect();
            let log = std::env::var_os("TRACE_FEM_MESH").is_some();
            let before = m.tets.len();
            m.refine_rounds(&fs, max_tets.max(before), log);
            if log {
                eprintln!(
                    "  fringe beside copper: {before} -> {} tetrahedra",
                    m.tets.len()
                );
            }
        }
        m
    }

    /// The fringe beside each copper outline (not ground): within two gaps
    /// to the nearest sheet below or above (the substrate's height),
    /// tetrahedra no wider than one gap across the sheet's plane.
    fn fringe_features(&self) -> Vec<Feature> {
        let tol = self.tol();
        let mut out = Vec::new();
        let fringe_h: f64 = std::env::var("TRACE_FEM_FRINGE_H")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2.0);
        for s in self.sheets.iter().filter(|s| s.net != 0) {
            let gap = self
                .sheets
                .iter()
                .filter(|o| o.axis == s.axis && (o.at - s.at).abs() > tol)
                .map(|o| (o.at - s.at).abs())
                .fold(f64::MAX, f64::min);
            if gap == f64::MAX {
                continue;
            }
            let pts: Vec<[f64; 2]> = match s.disc {
                Some((c, r)) => vec![[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]],
                None => s.poly.clone(),
            };
            if pts.is_empty() {
                continue;
            }
            let (u, v) = others(s.axis);
            let mut boxed = |a: [f64; 2], b: [f64; 2]| {
                let mut lo = [0.0; 3];
                let mut hi = [0.0; 3];
                lo[s.axis] = s.at - gap;
                hi[s.axis] = s.at + gap;
                lo[u] = a[0].min(b[0]) - 2.0 * gap;
                hi[u] = a[0].max(b[0]) + 2.0 * gap;
                lo[v] = a[1].min(b[1]) - 2.0 * gap;
                hi[v] = a[1].max(b[1]) + 2.0 * gap;
                out.push(Feature {
                    axis: s.axis,
                    lo,
                    hi,
                    h: fringe_h * gap,
                    poly: None,
                    pri: 1,
                });
            };
            // A band along each edge (the field fringes there; under the
            // middle of a patch it is even); a long outline as one box.
            let n = pts.len();
            if s.disc.is_none() && (3..=64).contains(&n) {
                for i in 0..n {
                    boxed(pts[i], pts[(i + 1) % n]);
                }
            } else {
                let lo = [
                    pts.iter().map(|q| q[0]).fold(f64::MAX, f64::min),
                    pts.iter().map(|q| q[1]).fold(f64::MAX, f64::min),
                ];
                let hi = [
                    pts.iter().map(|q| q[0]).fold(f64::MIN, f64::max),
                    pts.iter().map(|q| q[1]).fold(f64::MIN, f64::max),
                ];
                boxed(lo, hi);
            }
        }
        out
    }

    /// A start mesh of second-order elements on every edge of the model when
    /// 85 % of `unknowns` hold it (`Setup.start`). A start merged to a third
    /// of them, as one is otherwise, can leave a tenth of fine copper out.
    pub fn every_edge(&self, f_ghz: f64, unknowns: usize) -> Mesh {
        self.mesh_grid(
            f_ghz,
            3.0,
            5.0,
            (0.85 * unknowns as f64 / 6.4) as usize,
            true,
        )
    }

    /// (`bare`: the grid alone when it fits, nothing refined about edges.)
    fn mesh_grid(
        &self,
        f_ghz: f64,
        per_lambda: f64,
        per_axis: f64,
        max_tets: usize,
        bare: bool,
    ) -> Mesh {
        // A grid too coarse for a barrel leaves nothing of it: a wire along
        // its axis, or no via at all (a through via between two ground vias
        // sent back -13 dB so where it does -30). More cells then.
        let mut most = max_tets;
        loop {
            let m = self.mesh_grid_of(f_ghz, per_lambda, per_axis, most, bare);
            if most >= 4 * max_tets || !self.lost(&m) {
                return m;
            }
            most = most * 3 / 2;
        }
    }

    /// Has the mesh no cell in some barrel?
    fn lost(&self, m: &Mesh) -> bool {
        let tol = self.tol();
        self.solids
            .iter()
            .filter(|s| {
                matches!(
                    (&s.fill, &s.shape),
                    (Fill::Pec { .. }, Shape::Cyl { r, .. }) if *r > 0.0
                )
            })
            .any(|s| {
                !m.tets.iter().any(|t| {
                    t.iter()
                        .all(|n| inside(&s.shape, m.nodes[*n as usize], tol))
                })
            })
    }

    fn mesh_grid_of(
        &self,
        f_ghz: f64,
        per_lambda: f64,
        per_axis: f64,
        max_tets: usize,
        bare: bool,
    ) -> Mesh {
        let lambda = C0 / (f_ghz * 1e9) / self.er_max().sqrt();
        let h = lambda / per_lambda;
        let tol = self.tol();
        let mut br: [Vec<f64>; 3] = Default::default();
        // Pad, antipad and barrel lines: hard in the plain grid; when that
        // is too big, soft, with the grid refined locally about them.
        let mut capl: [Vec<f64>; 3] = Default::default();
        // Lines that must stay: the box, sheets and dielectric layers.
        let mut hard: [Vec<f64>; 3] = Default::default();
        for a in 0..3 {
            hard[a].push(self.lo[a]);
            hard[a].push(self.hi[a]);
        }
        // A PML: its inner face and one line through it, 0.3 of the way
        // (two cells across, whatever the air's grid step). In a waveguide
        // that sends back -46 dB, three equal cells -45 (order 1: -42 and
        // -43), and a small antenna's mesh is mostly PML.
        for f in 0..6 {
            let d = self.walls[f].pml();
            if d > 0.0 {
                let a = f / 2;
                for t in [1.0, 0.7] {
                    hard[a].push(if f % 2 == 0 {
                        self.lo[a] + d * t
                    } else {
                        self.hi[a] - d * t
                    });
                }
            }
        }
        for s in &self.solids {
            if let (Fill::Dielectric { .. }, Shape::Box { lo, hi }) = (&s.fill, &s.shape) {
                for a in 0..3 {
                    hard[a].push(lo[a].clamp(self.lo[a], self.hi[a]));
                    hard[a].push(hi[a].clamp(self.lo[a], self.hi[a]));
                }
            }
        }
        for s in &self.sheets {
            hard[s.axis].push(s.at);
        }
        for l in &self.lumped {
            hard[l.axis].push(l.z);
            let (u, w) = others(l.axis);
            for (k, a) in [u, w].into_iter().enumerate() {
                hard[a].push(l.lo[k]);
                hard[a].push(l.hi[k]);
            }
        }
        let clamp = |a: usize, v: f64| v.clamp(self.lo[a], self.hi[a]);
        for s in &self.solids {
            match &s.shape {
                Shape::Box { lo, hi } => {
                    for a in 0..3 {
                        br[a].push(clamp(a, lo[a]));
                        br[a].push(clamp(a, hi[a]));
                    }
                }
                Shape::Cyl { axis, c, r, lo, hi } => {
                    br[*axis].push(clamp(*axis, *lo));
                    br[*axis].push(clamp(*axis, *hi));
                    let (u, v) = others(*axis);
                    for (k, a) in [u, v].into_iter().enumerate() {
                        br[a].push(clamp(a, c[k] - r));
                        br[a].push(clamp(a, c[k] + r));
                        // The axis stays, so a barrel is never lost
                        // (or, when that grid is too big, local
                        // refinement about it keeps it).
                        capl[a].push(clamp(a, c[k]));
                    }
                }
                Shape::Prism { axis, poly, lo, hi } => {
                    br[*axis].push(clamp(*axis, *lo));
                    br[*axis].push(clamp(*axis, *hi));
                    let (u, v) = others(*axis);
                    for p in poly {
                        br[u].push(clamp(u, p[0]));
                        br[v].push(clamp(v, p[1]));
                    }
                }
                Shape::Loft { .. } => {
                    let (lo, hi) = bounds(&s.shape);
                    for a in 0..3 {
                        br[a].push(clamp(a, lo[a]));
                        br[a].push(clamp(a, hi[a]));
                    }
                }
            }
        }
        // The nets the wave ports drive, with the port's face (axis, at).
        let driven: Vec<(u32, usize, f64)> = self
            .ports
            .iter()
            .filter(|p| !p.passive)
            .flat_map(|p| {
                let at = if p.high {
                    self.hi[p.axis]
                } else {
                    self.lo[p.axis]
                };
                match p.mode {
                    Mode::Tem { signal } => vec![(signal, p.axis, at)],
                    Mode::Diff { plus, minus } => vec![(plus, p.axis, at), (minus, p.axis, at)],
                    Mode::Te10 => Vec::new(),
                }
            })
            .collect();
        // Does sheet `s` reach a port face of its own net?
        let at_port = |s: &Sheet| {
            let (u, v) = others(s.axis);
            driven.iter().any(|&(n, a, at)| {
                if n != s.net || a == s.axis || s.poly.is_empty() {
                    return false;
                }
                let k = if a == u {
                    0
                } else if a == v {
                    1
                } else {
                    return false;
                };
                let lo = s.poly.iter().map(|p| p[k]).fold(f64::MAX, f64::min);
                let hi = s.poly.iter().map(|p| p[k]).fold(f64::MIN, f64::max);
                lo <= at + tol && hi >= at - tol
            })
        };
        let fringe = fringe_mode() == Fringe::Lines;
        // The fringe lines (below), at one and at three gaps: the first
        // thing given up when the grid is too big, before any outline
        // merges (merged first, they took a 0.5 mm inset's slot lines and
        // read a 5 GHz patch 6% high).
        let mut fr: [[Vec<f64>; 3]; 2] = Default::default();
        for s in &self.sheets {
            br[s.axis].push(s.at);
            let (u, v) = others(s.axis);
            // A driven sheet that reaches its port (the trace a port
            // launches) keeps its outline: the wave ports take their mode
            // from the mesh's own triangles, which must see the trace's
            // width. Other copper (a cut-out's many nets, the rest of a
            // driven net's route) is detail the passes refine.
            // (In a grid too big for every outline, only where the sheet
            // meets the port face.)
            let keep = s.net != 0 && at_port(s);
            let to = if keep { &mut capl } else { &mut br };
            for p in &s.poly {
                to[u].push(clamp(u, p[0]));
                to[v].push(clamp(v, p[1]));
            }
            // The fringe beside the copper: lines one and three times the
            // gap to the nearest sheet below or above (the substrate's
            // height) outside each outline. The field that fringes there
            // sets a patch's effective length; without them the grid
            // graded from the edge to λ/6 within 2 mm, the passes found
            // 43% of the error in flat 10 mm tetrahedra beside the
            // patch's edges, and its resonance read 2-5% low.
            if s.net != 0 && fringe {
                let gap = self
                    .sheets
                    .iter()
                    .filter(|o| o.axis == s.axis && (o.at - s.at).abs() > tol)
                    .map(|o| (o.at - s.at).abs())
                    .fold(f64::MAX, f64::min);
                if gap < f64::MAX {
                    for p in &s.poly {
                        for (i, m) in [1.0, 3.0].into_iter().enumerate() {
                            for sg in [-1.0, 1.0] {
                                fr[i][u].push(clamp(u, p[0] + sg * m * gap));
                                fr[i][v].push(clamp(v, p[1] + sg * m * gap));
                            }
                        }
                    }
                }
            }
            if keep {
                for &(n, a, at) in &driven {
                    if n != s.net || a == s.axis {
                        continue;
                    }
                    let k = if a == u { 0 } else { 1 };
                    let o = [u, v][1 - k];
                    for p in &s.poly {
                        if (p[k] - at).abs() < tol {
                            hard[o].push(clamp(o, p[1 - k]));
                        }
                    }
                }
            }
            // Where its edges meet the port faces (a trace crossing at an
            // angle has no corner there), so the port sees its width.
            if keep {
                for &(n, a, at) in &driven {
                    if n != s.net || a == s.axis {
                        continue;
                    }
                    let k = if a == u { 0 } else { 1 };
                    let o = [u, v][1 - k];
                    for i in 0..s.poly.len() {
                        let (p, q) = (s.poly[i], s.poly[(i + 1) % s.poly.len()]);
                        if (p[k] - at) * (q[k] - at) < 0.0 {
                            let t = (at - p[k]) / (q[k] - p[k]);
                            hard[o].push(clamp(o, p[1 - k] + (q[1 - k] - p[1 - k]) * t));
                        }
                    }
                }
            }
            let caps: Vec<([f64; 2], f64)> = s
                .holes
                .iter()
                .flat_map(|(a, b, r)| [(*a, *r), (*b, *r)])
                .chain(s.disc.iter().copied())
                .collect();
            // Pads and antipads keep their extents too: merged away, a
            // via's clearance ring can close up and short it to a plane.
            for (c, r) in &caps {
                capl[u].push(clamp(u, c[0]));
                capl[v].push(clamp(v, c[1]));
                capl[u].push(clamp(u, c[0] - r));
                capl[u].push(clamp(u, c[0] + r));
                capl[v].push(clamp(v, c[1] - r));
                capl[v].push(clamp(v, c[1] + r));
            }
        }
        // A wave port's rectangle: hard, so its aperture is whole. Merged
        // away in a grid too big (a coax-fed patch's), the triangles across
        // its edges fell out of the port and left holes in it: the coax's
        // shield open on one side, its 74 ohm read 83.
        for p in &self.ports {
            let (u, v) = others(p.axis);
            hard[u].push(clamp(u, p.lo[0]));
            hard[u].push(clamp(u, p.hi[0]));
            hard[v].push(clamp(v, p.lo[1]));
            hard[v].push(clamp(v, p.hi[1]));
        }
        // Also at least `per_axis` cells across every axis, so small cross
        // sections start with some resolution.
        let ext = (0..3)
            .map(|a| self.hi[a] - self.lo[a])
            .fold(0.0f64, f64::max);
        let r_min = self
            .solids
            .iter()
            .filter_map(|s| match (&s.fill, &s.shape) {
                (Fill::Pec { .. }, Shape::Cyl { r, .. }) => Some(*r),
                _ => None,
            })
            .chain(self.sheets.iter().flat_map(|s| {
                s.holes
                    .iter()
                    .map(|h| h.2)
                    .chain(s.disc.iter().map(|d| d.1))
                    .collect::<Vec<_>>()
            }))
            .fold(ext, f64::min);
        let lines_h = |hard: &[Vec<f64>; 3],
                       soft: &[Vec<f64>; 3],
                       d: f64,
                       pa: f64,
                       h: f64|
         -> Vec<Vec<f64>> {
            (0..3)
                .map(|a| {
                    axis_lines(
                        merge_lines(&hard[a], &soft[a], d.max(tol)),
                        h.min((self.hi[a] - self.lo[a]) / pa),
                        tol,
                    )
                })
                .collect()
        };
        let lines = |hard: &[Vec<f64>; 3], soft: &[Vec<f64>; 3], d: f64, pa: f64| {
            lines_h(hard, soft, d, pa, h)
        };
        let count = |g: &[Vec<f64>]| 6 * (g[0].len() - 1) * (g[1].len() - 1) * (g[2].len() - 1);
        let log = std::env::var_os("TRACE_FEM_MESH").is_some();
        let plain = |g: &[Vec<f64>]| {
            let mut m = self.cut(g, f_ghz, max_tets);
            if bare {
                return m;
            }
            let mut feats = Vec::new();
            if self.sheets.iter().any(|s| self.long_outline(s)) {
                feats = self.outline_features();
            }
            m.refine_about(&feats, max_tets * 3 / 2, max_tets * 3 / 2, log);
            m
        };
        // The plain grid: every pad, antipad and barrel line through the
        // whole box, merged until it fits.
        let mut all = hard.clone();
        for a in 0..3 {
            all[a].extend_from_slice(&capl[a]);
        }
        // With the fringe lines (both, then the near ones), unmerged.
        for keep in [2usize, 1] {
            let mut soft = br.clone();
            for f in fr.iter().take(keep) {
                for a in 0..3 {
                    soft[a].extend_from_slice(&f[a]);
                }
            }
            if fr[0].iter().all(|f| f.is_empty()) {
                break;
            }
            let g = lines(&all, &soft, 0.0, per_axis);
            let tets = count(&g);
            if log {
                eprintln!(
                    "  start mesh: fringe {keep}, lines {} x {} x {}, {tets} tetrahedra",
                    g[0].len(),
                    g[1].len(),
                    g[2].len()
                );
            }
            if tets <= max_tets && std::env::var_os("TRACE_FEM_LOCAL").is_none() {
                return plain(&g);
            }
        }
        let mut d = 0.0f64;
        loop {
            let g = lines(&all, &br, d, per_axis);
            let tets = count(&g);
            if log {
                eprintln!(
                    "  start mesh: merge {:.1} um, lines {} x {} x {}, {tets} tetrahedra",
                    d * 1e6,
                    g[0].len(),
                    g[1].len(),
                    g[2].len()
                );
            }
            if tets <= max_tets && std::env::var_os("TRACE_FEM_LOCAL").is_none() {
                return plain(&g);
            }
            // Never merge past about a barrel's radius: coarser than that,
            // a via can lose its own hole in the planes.
            if d > ext || d > 1.5 * r_min {
                break;
            }
            d = (d * 1.4).max(ext * 1e-3);
        }
        // Too big (a board cut-out: every via's rings would run through
        // the whole box): a coarse grid on the layers and the ports, then
        // refined about each barrel, pad and antipad only.
        for a in 0..3 {
            br[a].extend_from_slice(&capl[a]);
        }
        let feats = self.features(false);
        let budget = if feats.is_empty() {
            max_tets
        } else {
            max_tets / 4
        };
        // Lines a micron or two apart (trace edges meeting at a bend)
        // would grade the grid down to that gap: one line for each such
        // cluster, the box's own faces kept.
        let near = 2e-6f64.min(ext * 1e-3);
        for a in 0..3 {
            let (b0, b1) = (self.lo[a], self.hi[a]);
            let mut v = std::mem::take(&mut hard[a]);
            v.sort_by(|x, y| x.total_cmp(y));
            let mut out: Vec<f64> = Vec::with_capacity(v.len());
            for x in v {
                match out.last_mut() {
                    Some(l) if x - *l < near => {
                        if (x - b1).abs() < tol {
                            *l = x;
                        }
                    }
                    _ => out.push(x),
                }
            }
            if let Some(f) = out.first_mut() {
                *f = f.min(b0);
            }
            hard[a] = out;
            if log {
                eprintln!("  hard lines on axis {a}: {}", hard[a].len());
            }
        }
        let mut d = 0.0f64;
        // The step per wavelength gives way last: a high frequency in a
        // big box (a 2.45 GHz patch at 10 GHz: 421k tetrahedra against
        // 17k allowed, a 10 GB factor) starts coarser than lambda/N and
        // the passes refine it where the error is.
        let mut hc = h;
        let widest = (0..3).map(|a| self.hi[a] - self.lo[a]).fold(0.0, f64::max);
        let g = loop {
            // A few cells across each axis is enough here: the local
            // refinement puts the resolution where the copper is.
            let g = lines_h(&hard, &br, d, per_axis.min(5.0), hc);
            let tets = count(&g);
            if log {
                eprintln!(
                    "  coarse mesh: merge {:.1} um, lines {} x {} x {}, {tets} tetrahedra",
                    d * 1e6,
                    g[0].len(),
                    g[1].len(),
                    g[2].len()
                );
            }
            // (A step wider than the box from the start is no reason to stop:
            // a pad's 4.6 mm window at 10 GHz kept 272k unknowns of 180k.)
            if tets <= budget || hc > widest.max(h) {
                break g;
            }
            if d > ext {
                hc *= 1.25;
            } else {
                d = (d * 1.4).max(ext * 1e-3);
            }
        };
        if log && hc > h {
            eprintln!(
                "  start step {:.2} mm (lambda/N {:.2} mm) to fit",
                hc * 1e3,
                h * 1e3
            );
        }
        let mut m = self.cut(&g, f_ghz, max_tets);
        // Up to half the unknowns (not a third): a start that misses its
        // vias is no start at all.
        // The driven copper may take up to half the unknowns (it must
        // be whole); the rest (rings, other nets' pads) only up to a
        // quarter, so at least three passes fit after it and the passes,
        // which know where the field is, spend the room.
        let base = m.clone();
        m.short = !m.refine_about(&feats, max_tets * 3 / 2, max_tets * 3 / 4, log);
        if m.short {
            // Pads on a board with fine tracks: the least that will do.
            let mut l = base;
            let feats = self.features(true);
            l.short = !l.refine_about(&feats, max_tets * 3 / 2, max_tets * 3 / 4, log);
            if !l.short || path_breaks(self, &l).len() < path_breaks(self, &m).len() {
                m = l;
            }
        }
        m
    }

    /// Does a lumped port stand up on the sheet (a line's, from its ground)?
    fn under_port(&self, s: &Sheet) -> bool {
        let tol = self.tol();
        self.lumped.iter().any(|l| {
            let (a, b) = others(l.axis);
            let k = usize::from(b == s.axis);
            let mut p = [0.0; 3];
            p[l.axis] = l.z;
            p[[a, b][1 - k]] = 0.5 * (l.lo[1 - k] + l.hi[1 - k]);
            p[s.axis] = s.at;
            l.axis != s.axis
                && (l.lo[k] - tol..=l.hi[k] + tol).contains(&s.at)
                && on_sheet(s, p, tol)
        })
    }

    /// Is a sheet under a lumped port (a pin's pads)? It counts as driven.
    fn at_lumped(&self, s: &Sheet) -> bool {
        let tol = self.tol();
        self.lumped.iter().any(|l| {
            s.axis == l.axis && (l.z - s.at).abs() < tol && {
                let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
                for q in s.poly.iter().chain(s.disc.iter().map(|d| &d.0)) {
                    for k in 0..2 {
                        lo[k] = lo[k].min(q[k]);
                        hi[k] = hi[k].max(q[k]);
                    }
                }
                if let Some((c, r)) = s.disc {
                    for k in 0..2 {
                        lo[k] = lo[k].min(c[k] - r);
                        hi[k] = hi[k].max(c[k] + r);
                    }
                }
                let m = 0.5 * (l.hi[0] - l.lo[0]).max(l.hi[1] - l.lo[1]);
                (0..2).all(|k| lo[k] <= l.hi[k] + m && hi[k] >= l.lo[k] - m)
            }
        })
    }

    /// Is a sheet a long outline that a lumped port drives? Not a board's
    /// pour under a pin, of hundreds of corners and narrow clearances all
    /// round: following those would take the whole start mesh.
    fn long_outline(&self, s: &Sheet) -> bool {
        let n = s.poly.len();
        // (A line whose port stands on it from its ground: any that is no
        // plain strip.)
        // (Or an angled one of square corners, as a tee among parts' pads:
        // a pad's own round-off, an octagon, is none.)
        let square = || {
            (0..n).all(|i| {
                let (a, b) = (s.poly[i], s.poly[(i + 1) % n]);
                (a[0] - b[0]).abs() < self.tol() || (a[1] - b[1]).abs() < self.tol()
            })
        };
        ((9..=64).contains(&n) || (5..9).contains(&n) && square()) && self.at_lumped(s)
            || (5..=64).contains(&n) && s.net != 0 && self.under_port(s)
    }

    /// `features` of long driven outlines, which the plain grid needs too:
    /// its lines only cut a slanted edge into steps.
    fn outline_features(&self) -> Vec<Feature> {
        let tol = self.tol();
        let mut out = Vec::new();
        // A long outline a lumped port drives (a Vivaldi's taper): cells
        // of 0.6 each edge's length along it, so short edges (the taper's
        // throat) are resolved where the merged grid would close the slot,
        // and no wider than the slot to the edge it faces: 11 mm cells
        // beside a 2 mm slot read S11 0.68 where fine ones came to 0.5.
        for s in &self.sheets {
            // Not a pour round a port's pads: its hundreds of corners, some
            // a nanometre apart, took the whole start mesh.
            if !self.long_outline(s) {
                continue;
            }
            let (u, v) = others(s.axis);
            let n = s.poly.len();
            let edge = |i: usize| (s.poly[i % n], s.poly[(i + 1) % n]);
            for i in 0..n {
                let (a, b) = edge(i);
                let d = [b[0] - a[0], b[1] - a[1]];
                let len = d[0].hypot(d[1]);
                if len <= tol {
                    continue;
                }
                // Across the gap in front of `p`: the nearest edge that
                // lies about along the normal, with no metal between.
                let gap = |p: [f64; 2]| -> f64 {
                    let mut best = f64::MAX;
                    for j in (0..n).filter(|&j| j != i) {
                        let (c, e) = edge(j);
                        let g = [e[0] - c[0], e[1] - c[1]];
                        let l2 = (g[0] * g[0] + g[1] * g[1]).max(1e-300);
                        let t = ((p[0] - c[0]) * g[0] + (p[1] - c[1]) * g[1]) / l2;
                        let t = t.clamp(0.0, 1.0);
                        let w = [c[0] + t * g[0] - p[0], c[1] + t * g[1] - p[1]];
                        let r = w[0].hypot(w[1]);
                        let off = (w[0] * d[0] + w[1] * d[1]).abs() / len;
                        let mid = [p[0] + w[0] / 2.0, p[1] + w[1] / 2.0];
                        if r > tol && r < best && off < 0.7 * r && !point_in_poly(&s.poly, mid, 0.0)
                        {
                            best = r;
                        }
                    }
                    best
                };
                let mut t = 0.0;
                while t < len {
                    let at = |t: f64| [a[0] + d[0] * t / len, a[1] + d[1] * t / len];
                    let h = (0.6 * len).min(1.4 * gap(at(t))).max(len / 64.0);
                    // One piece an edge, as long as nothing faces it.
                    let step = if h < 0.6 * len {
                        h.max(len / 16.0)
                    } else {
                        len
                    };
                    let to = (t + step).min(len);
                    // No sliver of a piece left at the end.
                    let to = if len - to < 0.3 * h { len } else { to };
                    let (p, q) = (at(t), at(to));
                    let mut flo = [0.0; 3];
                    let mut fhi = [0.0; 3];
                    flo[s.axis] = s.at - 1e3 * tol;
                    fhi[s.axis] = s.at + 1e3 * tol;
                    flo[u] = p[0].min(q[0]) - h;
                    fhi[u] = p[0].max(q[0]) + h;
                    flo[v] = p[1].min(q[1]) - h;
                    fhi[v] = p[1].max(q[1]) + h;
                    out.push(Feature {
                        axis: s.axis,
                        lo: flo,
                        hi: fhi,
                        h,
                        poly: None,
                        pri: 0,
                    });
                    t = to;
                }
            }
        }
        out
    }

    /// A grid's mesh, in an open model with no edge past half the free
    /// wavelength (a grid merged to fit had cells of three wavelengths).
    fn cut(&self, g: &[Vec<f64>], f_ghz: f64, cap: usize) -> Mesh {
        let mut m = kuhn(&g[0], &g[1], &g[2]);
        if self.walls.iter().any(|w| w.is_open()) {
            let before = m.tets.len();
            m.no_longer(0.5 * C0 / (f_ghz * 1e9), cap);
            if std::env::var_os("TRACE_FEM_MESH").is_some() && m.tets.len() > before {
                eprintln!(
                    "  no edge over half a wave: {before} -> {} tetrahedra",
                    m.tets.len()
                );
            }
        }
        m
    }

    /// Where the starting mesh must be fine (board cut-outs): each barrel
    /// (cells no wider than its radius, so it has nodes inside), each pad
    /// (its radius) and each antipad ring (its width, so the ring stays
    /// open between pad and plane); and the copper of the driven nets
    /// (half a trace's width), so the path from port to via is whole.
    /// Those of the driven nets come first (`pri` 0).
    ///
    /// `light`: the least that keeps the copper whole (cells a trace's
    /// full width, a narrower zone round a lumped port), for a mesh that
    /// has no room for the rest.
    fn features(&self, light: bool) -> Vec<Feature> {
        let tol = self.tol();
        let mut out = Vec::new();
        let mut nets: Vec<u32> = Vec::new();
        for p in self.ports.iter().filter(|p| !p.passive) {
            match p.mode {
                Mode::Tem { signal } => nets.push(signal),
                Mode::Diff { plus, minus } => nets.extend([plus, minus]),
                Mode::Te10 => {}
            }
        }
        let driven = |n: u32| n != 0 && nets.contains(&n);
        // Radii about each centre, by plane axis, for the rings' widths.
        let key =
            |a: usize, c: [f64; 2]| (a, (c[0] / tol).round() as i64, (c[1] / tol).round() as i64);
        let mut inner: HashMap<(usize, i64, i64), Vec<f64>> = HashMap::new();
        for s in &self.solids {
            if let (Fill::Pec { net }, Shape::Cyl { axis, c, r, lo, hi }) = (&s.fill, &s.shape) {
                inner.entry(key(*axis, *c)).or_default().push(*r);
                let (u, v) = others(*axis);
                let mut flo = [0.0; 3];
                let mut fhi = [0.0; 3];
                flo[*axis] = *lo;
                fhi[*axis] = *hi;
                flo[u] = c[0] - 1.5 * r;
                fhi[u] = c[0] + 1.5 * r;
                flo[v] = c[1] - 1.5 * r;
                fhi[v] = c[1] + 1.5 * r;
                out.push(Feature {
                    axis: *axis,
                    lo: flo,
                    hi: fhi,
                    h: *r,
                    poly: None,
                    pri: (!driven(*net)) as u8,
                });
            }
        }
        for s in &self.sheets {
            if let Some((c, r)) = s.disc {
                inner.entry(key(s.axis, c)).or_default().push(r);
            }
        }
        for s in &self.sheets {
            let (u, v) = others(s.axis);
            let pri = (!(driven(s.net) || self.at_lumped(s))) as u8;
            let mut push = |c0: [f64; 2], c1: [f64; 2], r: f64, h: f64, pri: u8| {
                let mut flo = [0.0; 3];
                let mut fhi = [0.0; 3];
                flo[s.axis] = s.at - 1e3 * tol;
                fhi[s.axis] = s.at + 1e3 * tol;
                flo[u] = c0[0].min(c1[0]) - r - h;
                fhi[u] = c0[0].max(c1[0]) + r + h;
                flo[v] = c0[1].min(c1[1]) - r - h;
                fhi[v] = c0[1].max(c1[1]) + r + h;
                out.push(Feature {
                    axis: s.axis,
                    lo: flo,
                    hi: fhi,
                    h,
                    poly: None,
                    pri,
                });
            };
            if let Some((c, r)) = s.disc {
                push(c, c, r, r, pri);
            }
            for &(a, b, r) in &s.holes {
                // The ring: from the largest pad or barrel inside the hole
                // out to the hole's edge.
                let pad = inner.get(&key(s.axis, a)).map_or(0.0, |rs| {
                    rs.iter()
                        .copied()
                        .filter(|&x| x < r - tol)
                        .fold(0.0, f64::max)
                });
                let w = (r - pad).max(0.1 * r);
                // A ring about a driven via comes first.
                let ring_pri = (!self.solids.iter().any(|so| {
                    matches!((&so.fill, &so.shape),
                        (Fill::Pec { net }, Shape::Cyl { c, .. })
                            if driven(*net) && (c[0] - a[0]).hypot(c[1] - a[1]) < r)
                })) as u8;
                // Rings come after the driven copper: a coarse ring
                // cannot short the via (no edge lies on both pad and
                // plane), it only starts the gap too wide, which the passes
                // refine; a broken trace leaves no path at all.
                let _ = ring_pri;
                // A slot a driven line crosses (a slot antenna's): it is
                // the radiator, first too.
                let (hlo, hhi) = (
                    [a[0].min(b[0]) - r, a[1].min(b[1]) - r],
                    [a[0].max(b[0]) + r, a[1].max(b[1]) + r],
                );
                // (Long and thin: a via's clearance under a driven pad is no
                // slot. With one in every plane first, a pair's 5 mil lines
                // got no cells.)
                let slot = (b[0] - a[0]).hypot(b[1] - a[1]) > 4.0 * r;
                let fed = slot
                    && self.sheets.iter().any(|t| {
                        t.axis == s.axis
                            && (t.at - s.at).abs() > tol
                            && (driven(t.net) || self.at_lumped(t) || self.under_port(t))
                            && !t.poly.is_empty()
                            && (0..2).all(|k| {
                                let lo = t.poly.iter().map(|q| q[k]).fold(f64::MAX, f64::min);
                                let hi = t.poly.iter().map(|q| q[k]).fold(f64::MIN, f64::max);
                                lo <= hhi[k] && hi >= hlo[k]
                            })
                    });
                push(a, b, r, w, (!fed) as u8);
            }
            // A driven trace or pad: cells of 0.6 its width along it (a
            // 45-degree strip still has a chain of edges inside it).
            if pri == 0 && s.poly.len() >= 3 && s.poly.len() <= 8 {
                let n = s.poly.len();
                let mut w = f64::MAX;
                for i in 0..n {
                    let (a, b) = (s.poly[i], s.poly[(i + 1) % n]);
                    let l = (b[0] - a[0]).hypot(b[1] - a[1]);
                    if l > tol {
                        w = w.min(l);
                    }
                }
                if w < f64::MAX {
                    let mut flo = [0.0; 3];
                    let mut fhi = [0.0; 3];
                    flo[s.axis] = s.at - 1e3 * tol;
                    fhi[s.axis] = s.at + 1e3 * tol;
                    flo[u] = s.poly.iter().map(|q| q[0]).fold(f64::MAX, f64::min);
                    fhi[u] = s.poly.iter().map(|q| q[0]).fold(f64::MIN, f64::max);
                    flo[v] = s.poly.iter().map(|q| q[1]).fold(f64::MAX, f64::min);
                    fhi[v] = s.poly.iter().map(|q| q[1]).fold(f64::MIN, f64::max);
                    out.push(Feature {
                        axis: s.axis,
                        lo: flo,
                        hi: fhi,
                        h: if light { w } else { 0.6 * w },
                        poly: Some(s.poly.clone()),
                        pri: 0,
                    });
                }
            }
        }
        out.extend(self.outline_features());
        // Each lumped port: cells no wider than its narrower side over it
        // and two sides round it (a Vivaldi's 0.5 mm feed gap in 12 mm
        // cells read open).
        for l in &self.lumped {
            let (u, v) = others(l.axis);
            let side = (l.hi[0] - l.lo[0]).min(l.hi[1] - l.lo[1]).max(tol);
            let m = if light { 0.5 } else { 2.0 } * side;
            let mut flo = [0.0; 3];
            let mut fhi = [0.0; 3];
            flo[l.axis] = l.z - m;
            fhi[l.axis] = l.z + m;
            flo[u] = l.lo[0] - m;
            fhi[u] = l.hi[0] + m;
            flo[v] = l.lo[1] - m;
            fhi[v] = l.hi[1] + m;
            out.push(Feature {
                axis: l.axis,
                lo: flo,
                hi: fhi,
                h: side,
                poly: None,
                pri: 0,
            });
        }
        out
    }

    /// The complex relative permittivity at a point (later solids win).
    pub fn eps_at(&self, p: [f64; 3]) -> c64 {
        self.at(p).0
    }

    /// The tetrahedra too big for the metal a lumped port drives (a
    /// dipole's or monopole's rod): those over its box with an edge
    /// longer than 2.5 times its smallest size.
    fn thin_driven_metal(&self, mesh: &Mesh) -> Vec<bool> {
        let tol = self.tol();
        let boxes: Vec<([f64; 3], [f64; 3], f64)> = self
            .solids
            .iter()
            .filter(|s| matches!(s.fill, Fill::Pec { .. }))
            .map(|s| match s.shape {
                Shape::Box { lo, hi } => {
                    let d = (0..3).map(|a| hi[a] - lo[a]).fold(f64::MAX, f64::min);
                    (lo, hi, d)
                }
                Shape::Cyl { axis, c, r, lo, hi } => {
                    let (u, v) = others(axis);
                    let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
                    a[axis] = lo;
                    b[axis] = hi;
                    a[u] = c[0] - r;
                    b[u] = c[0] + r;
                    a[v] = c[1] - r;
                    b[v] = c[1] + r;
                    (a, b, 2.0 * r)
                }
                Shape::Prism { lo, hi, .. } => {
                    let (a, b) = bounds(&s.shape);
                    (a, b, hi - lo)
                }
                Shape::Loft { .. } => {
                    let (a, b) = bounds(&s.shape);
                    let d = (0..3).map(|k| b[k] - a[k]).fold(f64::MAX, f64::min);
                    (a, b, d)
                }
            })
            .filter(|(lo, hi, _)| {
                self.lumped.iter().any(|l| {
                    let (u, v) = others(l.axis);
                    let (mut pl, mut ph) = ([0.0; 3], [0.0; 3]);
                    pl[l.axis] = l.z;
                    ph[l.axis] = l.z;
                    pl[u] = l.lo[0];
                    ph[u] = l.hi[0];
                    pl[v] = l.lo[1];
                    ph[v] = l.hi[1];
                    (0..3).all(|a| pl[a] <= hi[a] + tol && ph[a] >= lo[a] - tol)
                })
            })
            .collect();
        mesh.tets
            .iter()
            .map(|t| {
                if boxes.is_empty() {
                    return false;
                }
                let p = tet_nodes(mesh, t);
                let lo: [f64; 3] =
                    std::array::from_fn(|a| p.iter().map(|q| q[a]).fold(f64::MAX, f64::min));
                let hi: [f64; 3] =
                    std::array::from_fn(|a| p.iter().map(|q| q[a]).fold(f64::MIN, f64::max));
                let mut edge = 0.0f64;
                for i in 0..4 {
                    for j in i + 1..4 {
                        edge = edge.max(dot(sub(p[i], p[j]), sub(p[i], p[j])).sqrt());
                    }
                }
                boxes.iter().any(|(bl, bh, d)| {
                    edge > 2.5 * d && (0..3).all(|a| lo[a] <= bh[a] && hi[a] >= bl[a])
                })
            })
            .collect()
    }

    /// Which of the solids `of` that are metal the mesh passes over: no
    /// tetrahedron has its middle in them, so they are not there at all.
    /// Metal wholly outside the model (the other half of a connector cut by
    /// a symmetry plane) is not missed.
    fn missed_metal(&self, mesh: &Mesh, of: &[usize]) -> Vec<usize> {
        let tol = self.tol();
        let mid: Vec<[f64; 3]> = (mesh.tets.iter())
            .map(|t| {
                let p = tet_nodes(mesh, t);
                std::array::from_fn(|a| p.iter().map(|q| q[a]).sum::<f64>() / 4.0)
            })
            .collect();
        (of.iter().copied())
            .filter(|&i| {
                let s = &self.solids[i];
                let (lo, hi) = bounds(&s.shape);
                let here = (0..3).all(|a| hi[a] > self.lo[a] + tol && lo[a] < self.hi[a] - tol);
                matches!(s.fill, Fill::Pec { .. })
                    && here
                    && !mid.iter().any(|p| inside(&s.shape, *p, tol))
            })
            .collect()
    }

    /// The tetrahedra to split where a sheet that a lumped port drives,
    /// one piece of copper, is in several in the mesh or ends short of
    /// where it should reach: those over its edge. Or better, the mesh's
    /// edges that pass right over the copper: split, each puts a node on it.
    fn torn_copper(&self, mesh: &Mesh) -> (Vec<bool>, Vec<(u32, u32)>) {
        let tol = self.tol();
        let mut marked = vec![false; mesh.tets.len()];
        let mut split = Vec::new();
        for s in self
            .sheets
            .iter()
            .filter(|s| s.net != 0 && s.disc.is_none())
        {
            // (Or stands between such, as a via made a ribbon does.)
            let fed = |s: &Sheet| self.at_lumped(s) || self.under_port(s);
            let joins = |s: &Sheet| {
                self.sheets.iter().any(|o| {
                    let on = |p: &[f64; 2]| {
                        let (u, v) = others(s.axis);
                        let mut q = [0.0; 3];
                        (q[s.axis], q[u], q[v]) = (s.at, p[0], p[1]);
                        on_sheet(o, q, tol)
                    };
                    o.net != 0 && o.axis != s.axis && fed(o) && s.poly.iter().any(on)
                })
            };
            if !fed(s) && !joins(s) {
                continue;
            }
            let (u, v) = others(s.axis);
            let on: Vec<bool> = mesh.nodes.iter().map(|p| on_sheet(s, *p, tol)).collect();
            let flat = |n: u32| (mesh.nodes[n as usize][s.axis] - s.at).abs() < tol;
            let mid = |ns: &[u32]| {
                let mut m = [0.0; 3];
                for n in ns {
                    m = add(m, scale(mesh.nodes[*n as usize], 1.0 / ns.len() as f64));
                }
                on_sheet(s, m, tol)
            };
            // The pieces: nodes joined by edges on the sheet.
            let mut up: HashMap<u32, u32> = HashMap::new();
            let top = |up: &HashMap<u32, u32>, mut a: u32| {
                while let Some(&b) = up.get(&a).filter(|&&b| b != a) {
                    a = b;
                }
                a
            };
            // Its net's copper in this plane, for what bridges a gap in it:
            // an edge from metal to metal over a gap too narrow for its
            // middle to be in.
            let near: Vec<&Sheet> = (self.sheets.iter())
                .filter(|o| o.net == s.net && o.axis == s.axis && (o.at - s.at).abs() < tol)
                .collect();
            let metal = |p: [f64; 3]| near.iter().any(|o| on_sheet(o, p, tol));
            let mut over = Vec::new();
            let mut across = Vec::new();
            for (ti, t) in mesh.tets.iter().enumerate() {
                let f: Vec<u32> = t.iter().copied().filter(|&n| flat(n)).collect();
                for (i, &a) in f.iter().enumerate() {
                    for &b in &f[..i] {
                        let two = [a, b].map(|n| mesh.nodes[n as usize]);
                        let at = |k: i32| {
                            let t = f64::from(k) / 32.0;
                            add(scale(two[0], 1.0 - t), scale(two[1], t))
                        };
                        if on[a as usize]
                            && metal(two[1])
                            && metal(at(16))
                            && (1..32).any(|k| !metal(at(k)))
                        {
                            split.push(ekey(a, b));
                        }
                        if !on[a as usize] && !on[b as usize] {
                            let (p, q) = (mesh.nodes[a as usize], mesh.nodes[b as usize]);
                            let at = |k: i32| {
                                let t = f64::from(k) / 16.0;
                                add(scale(p, 1.0 - t), scale(q, t))
                            };
                            if (1..16).any(|k| on_sheet(s, at(k), tol)) {
                                across.push(ekey(a, b));
                            }
                        }
                        if on[a as usize] && on[b as usize] && mid(&[a, b]) {
                            let (x, y) = (top(&up, a), top(&up, b));
                            up.entry(x).or_insert(x);
                            up.insert(x, y);
                            up.entry(y).or_insert(y);
                        }
                    }
                }
                let part = f.iter().any(|&n| !on[n as usize]);
                if f.len() == 3 && part && (mid(&f) || (0..3).any(|k| mid(&[f[k], f[(k + 1) % 3]])))
                {
                    over.push(ti);
                }
            }
            let mut pieces: Vec<u32> = up.keys().map(|&n| top(&up, n)).collect();
            pieces.sort_unstable();
            pieces.dedup();
            // Its corners, as far as its nodes go.
            let span = |k: usize| {
                let x = s.poly.iter().map(|p| p[k]);
                x.clone().fold(f64::MIN, f64::max) - x.fold(f64::MAX, f64::min)
            };
            let slack = 0.1 * span(0).max(span(1)) + tol;
            let short = [u, v].iter().enumerate().any(|(k, &a)| {
                let ends = |it: &mut dyn Iterator<Item = f64>| {
                    it.fold([f64::MAX, f64::MIN], |e, x| [e[0].min(x), e[1].max(x)])
                };
                let want = ends(&mut s.poly.iter().map(|p| p[k]));
                let got = ends(&mut up.keys().map(|&n| mesh.nodes[n as usize][a]));
                got[0] > want[0] + slack || got[1] < want[1] - slack
            });
            if pieces.len() != 1 || short {
                if std::env::var_os("TRACE_FEM_MESH").is_some() {
                    eprintln!(
                        "  net {}'s copper: {} pieces{}, {} tetrahedra over its edge of {}",
                        s.net,
                        pieces.len(),
                        if short { ", short" } else { "" },
                        over.len(),
                        mesh.tets.len()
                    );
                    for q in &pieces {
                        let own = up.keys().filter(|n| top(&up, **n) == *q);
                        let v: Vec<[f64; 3]> = own.map(|n| mesh.nodes[*n as usize]).collect();
                        let e = |k: usize, up: bool| {
                            let f = if up { f64::max } else { f64::min };
                            v.iter().map(|p| p[k]).reduce(f).unwrap_or(0.0) * 1e3
                        };
                        eprintln!(
                            "    {} nodes, {:.3}..{:.3}, {:.3}..{:.3} mm",
                            v.len(),
                            e(u, false),
                            e(u, true),
                            e(others(s.axis).1, false),
                            e(others(s.axis).1, true)
                        );
                    }
                }
                if across.is_empty() {
                    over.iter().for_each(|&ti| marked[ti] = true);
                }
                split.append(&mut across);
            }
        }
        split.sort_unstable();
        split.dedup();
        (marked, split)
    }

    /// The tetrahedra that lie over those solids and are too long for them.
    fn over_metal(&self, mesh: &Mesh, of: &[usize]) -> Vec<bool> {
        let boxes: Vec<([f64; 3], [f64; 3], f64)> = (of.iter())
            .map(|&i| {
                let (lo, hi) = bounds(&self.solids[i].shape);
                let d = (0..3).map(|a| hi[a] - lo[a]).fold(f64::MAX, f64::min);
                (lo, hi, d)
            })
            .collect();
        (mesh.tets.iter())
            .map(|t| {
                let p = tet_nodes(mesh, t);
                let lo: [f64; 3] =
                    std::array::from_fn(|a| p.iter().map(|q| q[a]).fold(f64::MAX, f64::min));
                let hi: [f64; 3] =
                    std::array::from_fn(|a| p.iter().map(|q| q[a]).fold(f64::MIN, f64::max));
                let mut edge = 0.0f64;
                for i in 0..4 {
                    for j in i + 1..4 {
                        edge = edge.max(dot(sub(p[i], p[j]), sub(p[i], p[j])).sqrt());
                    }
                }
                boxes.iter().any(|(bl, bh, d)| {
                    edge > *d && (0..3).all(|a| lo[a] <= bh[a] && hi[a] >= bl[a])
                })
            })
            .collect()
    }

    /// Is a point inside a PML (any wall's)?
    fn in_pml(&self, p: [f64; 3]) -> bool {
        (0..6).any(|f| {
            let d = self.walls[f].pml();
            let a = f / 2;
            d > 0.0
                && if f % 2 == 0 {
                    p[a] < self.lo[a] + d
                } else {
                    p[a] > self.hi[a] - d
                }
        })
    }

    /// The PML's coordinate stretch s along each axis at a point (1 outside
    /// every PML): s = 1 - jσ(ρ/d)², ρ the depth into the layer, σ set so
    /// a wave across and back is down exp(-PML_LN) at normal incidence.
    fn pml_stretch(&self, p: [f64; 3], k0: f64) -> [c64; 3] {
        let mut s = [c64::new(1.0, 0.0); 3];
        for f in 0..6 {
            let d = self.walls[f].pml();
            if d <= 0.0 {
                continue;
            }
            let a = f / 2;
            let depth = if f % 2 == 0 {
                self.lo[a] + d - p[a]
            } else {
                p[a] - (self.hi[a] - d)
            };
            if depth > 0.0 {
                let r = (depth / d).min(1.0);
                let sigma = 3.0 * PML_LN / (2.0 * k0 * d);
                s[a] = c64::new(1.0, -sigma * r * r);
            }
        }
        s
    }

    /// Material at a point: (complex Er, PEC net).
    pub(crate) fn at(&self, p: [f64; 3]) -> (c64, Option<u32>) {
        let mut eps = c64::new(self.er, 0.0);
        let mut pec = None;
        for s in &self.solids {
            if inside(&s.shape, p, 0.0) {
                match s.fill {
                    Fill::Dielectric { er, tand } => {
                        eps = c64::new(er, -er * tand);
                        pec = None;
                    }
                    Fill::Pec { net } => pec = Some(net),
                }
            }
        }
        (eps, pec)
    }

    /// The sheet or PEC wall (ground) a point lies on, for port modes:
    /// `conductor_at` without the solids.
    fn surface_conductor_at(&self, p: [f64; 3], tol: f64, port_face: usize) -> Option<u32> {
        for s in &self.sheets {
            if on_sheet(s, p, tol) {
                return Some(s.net);
            }
        }
        for a in 0..3 {
            for (side, b) in [(0, self.lo[a]), (1, self.hi[a])] {
                if 2 * a + side != port_face
                    && (p[a] - b).abs() < tol
                    && self.walls[2 * a + side].is_conductor()
                {
                    return Some(0);
                }
            }
        }
        None
    }

    /// The conductor a point lies on (for port modes): sheets, solids
    /// (touching counts), and PEC walls (ground).
    fn conductor_at(&self, p: [f64; 3], tol: f64, port_face: usize) -> Option<u32> {
        for s in &self.sheets {
            if on_sheet(s, p, tol) {
                return Some(s.net);
            }
        }
        // Later solids win, as in the 3D mesh: a dielectric cut out of a
        // metal solid after it (a coax's PTFE in its tube) is not metal.
        // Strictly inside across the port's face only, so the metal's own
        // surface (the tube's inner wall) still counts as metal, and a point
        // on the port's plane (the dielectric's end) counts as inside. (A
        // coax port once took the whole section for the tube: Z0 0.9 ohm.)
        let normal = port_face / 2;
        let mut net = None;
        for s in &self.solids {
            match s.fill {
                Fill::Pec { net: n } => {
                    if inside(&s.shape, p, tol) {
                        net = Some(n);
                    }
                }
                Fill::Dielectric { .. } => {
                    if net.is_some() && within_across(&s.shape, p, tol, normal) {
                        net = None;
                    }
                }
            }
        }
        if net.is_some() {
            return net;
        }
        for a in 0..3 {
            for (side, b) in [(0, self.lo[a]), (1, self.hi[a])] {
                if 2 * a + side != port_face
                    && (p[a] - b).abs() < tol
                    && self.walls[2 * a + side].is_conductor()
                {
                    return Some(0);
                }
            }
        }
        None
    }
}

fn others(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

/// The box a solid fits in.
fn bounds(s: &Shape) -> ([f64; 3], [f64; 3]) {
    match *s {
        Shape::Box { lo, hi } => (lo, hi),
        Shape::Cyl { axis, c, r, lo, hi } => {
            let (u, v) = others(axis);
            let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
            (a[axis], b[axis]) = (lo, hi);
            (a[u], b[u]) = (c[0] - r, c[0] + r);
            (a[v], b[v]) = (c[1] - r, c[1] + r);
            (a, b)
        }
        Shape::Prism {
            axis,
            ref poly,
            lo,
            hi,
        } => {
            let (u, v) = others(axis);
            let [l, h] = outline(poly);
            let (mut a, mut b) = ([0.0; 3], [0.0; 3]);
            (a[axis], b[axis]) = (lo, hi);
            (a[u], b[u], a[v], b[v]) = (l[0], h[0], l[1], h[1]);
            (a, b)
        }
        Shape::Loft { axis, ref rings } => {
            let (u, v) = others(axis);
            let (mut a, mut b) = ([f64::MAX; 3], [f64::MIN; 3]);
            for (z, r) in rings {
                let [l, h] = outline(r);
                for (k, l, h) in [(axis, *z, *z), (u, l[0], h[0]), (v, l[1], h[1])] {
                    (a[k], b[k]) = (a[k].min(l), b[k].max(h));
                }
            }
            (a, b)
        }
    }
}

pub(crate) fn inside(s: &Shape, p: [f64; 3], tol: f64) -> bool {
    match s {
        Shape::Box { lo, hi } => (0..3).all(|a| p[a] >= lo[a] - tol && p[a] <= hi[a] + tol),
        Shape::Cyl { axis, c, r, lo, hi } => {
            let (u, v) = others(*axis);
            let d = (p[u] - c[0]).hypot(p[v] - c[1]);
            p[*axis] >= lo - tol && p[*axis] <= hi + tol && d <= r + tol
        }
        Shape::Prism { axis, poly, lo, hi } => {
            let (u, v) = others(*axis);
            p[*axis] >= lo - tol && p[*axis] <= hi + tol && point_in_poly(poly, [p[u], p[v]], tol)
        }
        Shape::Loft { axis, rings } => {
            let (u, v) = others(*axis);
            ring_at(rings, p[*axis], tol).is_some_and(|r| point_in_poly(&r, [p[u], p[v]], tol))
        }
    }
}

/// Inside `s`, more than `tol` from its boundary in every direction except
/// along `normal` (there touching counts).
fn within_across(s: &Shape, p: [f64; 3], tol: f64, normal: usize) -> bool {
    match s {
        Shape::Box { lo, hi } => (0..3).all(|a| {
            let t = if a == normal { -tol } else { tol };
            p[a] >= lo[a] + t && p[a] <= hi[a] - t
        }),
        Shape::Cyl { axis, c, r, lo, hi } => {
            let (u, v) = others(*axis);
            let d = (p[u] - c[0]).hypot(p[v] - c[1]);
            let t = if *axis == normal { -tol } else { tol };
            p[*axis] >= lo + t && p[*axis] <= hi - t && d < r - tol
        }
        Shape::Prism { axis, poly, lo, hi } => {
            let (u, v) = others(*axis);
            let q = [p[u], p[v]];
            let t = if *axis == normal { -tol } else { tol };
            let rim = (0..poly.len())
                .any(|i| crate::fdtd::seg_dist(q, poly[i], poly[(i + 1) % poly.len()]) <= tol);
            p[*axis] >= lo + t && p[*axis] <= hi - t && !rim && crate::fdtd::point_in(poly, q)
        }
        Shape::Loft { axis, rings } => {
            let (u, v) = others(*axis);
            let q = [p[u], p[v]];
            let t = if *axis == normal { -tol } else { tol };
            ring_at(rings, p[*axis], -t).is_some_and(|r| {
                let n = r.len();
                let rim = (0..n).any(|i| crate::fdtd::seg_dist(q, r[i], r[(i + 1) % n]) <= tol);
                !rim && crate::fdtd::point_in(&r, q)
            })
        }
    }
}

/// How the fringe beside copper outlines gets its finer mesh.
#[derive(Clone, Copy, PartialEq)]
enum Fringe {
    /// Not at all (TRACE_FEM_FRINGE=none).
    None,
    /// Grid lines one and three gaps outside each outline, through the
    /// whole box (TRACE_FEM_FRINGE=lines).
    Lines,
    /// Local refinement within two gaps of each sheet (the default).
    Local,
}

fn fringe_mode() -> Fringe {
    match std::env::var("TRACE_FEM_FRINGE").as_deref() {
        Ok("none") => Fringe::None,
        Ok("lines") => Fringe::Lines,
        _ if std::env::var_os("TRACE_FEM_NOFRINGE").is_some() => Fringe::None,
        _ => Fringe::Local,
    }
}

fn signed_vol(p: [[f64; 3]; 4]) -> f64 {
    dot(cross(sub(p[1], p[0]), sub(p[2], p[0])), sub(p[3], p[0])) / 6.0
}

impl Model {
    /// Facets of at most 22.5 degrees on every cylinder (HFSS's default
    /// normal deviation): edges joining two nodes on a cylinder's surface
    /// that span more are split, with the local closure (`refine_with`
    /// local, as about pads), and the midpoints snapped; a few rounds. The
    /// grid gives a pin lines at its axis and edges only, which snap to an
    /// octagon: 10% less section than the circle, a coax read 3% high.
    /// (Grid lines at the facets' angles crowded the section, 0.04 mm
    /// cells under 4 mm ones, and the passes' longest-edge closure then
    /// ran through every layer: 544 tetrahedra marked grew 14k to 305k.)
    pub fn facet_round(&self, mesh: &mut Mesh, max_tets: usize) {
        if std::env::var_os("TRACE_FEM_NOSNAP").is_some() {
            return;
        }
        let cyls: Vec<(usize, [f64; 2], f64, f64, f64)> = self
            .solids
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Cyl { axis, c, r, lo, hi } => Some((axis, c, r, lo, hi)),
                _ => None,
            })
            .collect();
        if cyls.is_empty() {
            return;
        }
        let tol = self.tol();
        let log = std::env::var_os("TRACE_FEM_MESH").is_some();
        let cos_max = (std::f64::consts::PI / 8.0).cos();
        for _ in 0..4 {
            let mut edges: Vec<(u32, u32)> = Vec::new();
            let mut seen: std::collections::HashSet<(u32, u32)> = Default::default();
            for t in &mesh.tets {
                for (a, b) in LOCAL_EDGES {
                    let e = ekey(t[a], t[b]);
                    if !seen.insert(e) {
                        continue;
                    }
                    let (p, q) = (mesh.nodes[e.0 as usize], mesh.nodes[e.1 as usize]);
                    for &(axis, c, r, lo, hi) in &cyls {
                        let (u, v) = others(axis);
                        let on = |x: [f64; 3]| {
                            x[axis] >= lo - tol
                                && x[axis] <= hi + tol
                                && ((x[u] - c[0]).hypot(x[v] - c[1]) - r).abs() < 1e-6 * r
                        };
                        if !(on(p) && on(q)) {
                            continue;
                        }
                        let cs = ((p[u] - c[0]) * (q[u] - c[0]) + (p[v] - c[1]) * (q[v] - c[1]))
                            / (r * r);
                        if cs < cos_max {
                            edges.push(e);
                            break;
                        }
                    }
                }
            }
            if edges.is_empty() {
                break;
            }
            let before = mesh.clone();
            mesh.refine_with(&[], &edges, true);
            if log {
                eprintln!(
                    "  facets: {} surface edges over 22.5 degrees split: {} -> {} tetrahedra",
                    edges.len(),
                    before.tets.len(),
                    mesh.tets.len()
                );
            }
            if mesh.tets.len() > max_tets {
                *mesh = before;
                break;
            }
            self.snap_round(mesh);
        }
    }

    /// A long driven outline (a Vivaldi's taper) on its true line: where a
    /// mesh edge in its plane crosses it, the nearer end moves onto it
    /// (corners first). Left on the grid a slanted edge is a staircase,
    /// half a cell off across a slot a cell or two wide. The rules for a
    /// move are `snap_round`'s; a node also stays in every other face,
    /// sheet and port it lies on. Not for other sheets: it gained
    /// a PIFA and a probe patch nothing.
    fn snap_sheets(&self, mesh: &mut Mesh) -> usize {
        let tol = self.tol();
        let mut near: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut moved = 0;
        for s in self.sheets.iter().filter(|s| self.long_outline(s)) {
            let (u, v) = others(s.axis);
            let in_plane = |p: [f64; 3]| (p[s.axis] - s.at).abs() <= tol;
            // The sheet's plane: its edges, and the tetrahedra at its nodes.
            let mut edges: Vec<(u32, u32)> = Vec::new();
            near.clear();
            for (ti, t) in mesh.tets.iter().enumerate() {
                let on = t.map(|n| in_plane(mesh.nodes[n as usize]));
                for k in (0..4).filter(|&k| on[k]) {
                    near.entry(t[k]).or_default().push(ti as u32);
                }
                for (a, b) in LOCAL_EDGES {
                    if on[a] && on[b] {
                        edges.push(ekey(t[a], t[b]));
                    }
                }
            }
            edges.sort_unstable();
            edges.dedup();
            // The outline's nearest point.
            let foot = |q: [f64; 2]| -> ([f64; 2], f64) {
                let mut best = (q, f64::MAX);
                let mut take = |x: [f64; 2]| {
                    let d = (x[0] - q[0]).hypot(x[1] - q[1]);
                    if d < best.1 {
                        best = (x, d);
                    }
                };
                let along = |a: [f64; 2], b: [f64; 2]| {
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let l = d[0] * d[0] + d[1] * d[1];
                    let t = ((q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1]) / l.max(1e-300);
                    let t = t.clamp(0.0, 1.0);
                    [a[0] + t * d[0], a[1] + t * d[1]]
                };
                let round = |c: [f64; 2], r: f64| {
                    let d = [q[0] - c[0], q[1] - c[1]];
                    let l = d[0].hypot(d[1]);
                    (l > 1e-9 * r).then(|| [c[0] + d[0] * r / l, c[1] + d[1] * r / l])
                };
                match s.disc {
                    Some((c, r)) => {
                        if let Some(x) = round(c, r) {
                            take(x);
                        }
                    }
                    None => {
                        let n = s.poly.len();
                        (0..n).for_each(|i| take(along(s.poly[i], s.poly[(i + 1) % n])));
                        for &(a, b, r) in &s.holes {
                            if let Some(x) = round(along(a, b), r) {
                                take(x);
                            }
                        }
                    }
                }
                best
            };
            // May node `n` go to `q`? If so it does.
            let shift = |mesh: &mut Mesh, n: u32, q2: [f64; 2]| -> bool {
                let p = mesh.nodes[n as usize];
                let mut q = p;
                q[u] = q2[0];
                q[v] = q2[1];
                let stays = |a: usize, at: f64| (p[a] - at).abs() > tol || (q[a] - at).abs() <= tol;
                for a in [u, v] {
                    if !stays(a, self.lo[a]) || !stays(a, self.hi[a]) {
                        return false;
                    }
                    for (lo, hi, w) in [
                        (self.lo[a], self.hi[a], self.walls[2 * a].pml()),
                        (self.lo[a], self.hi[a], self.walls[2 * a + 1].pml()),
                    ] {
                        if w > 0.0 && (!stays(a, lo + w) || !stays(a, hi - w)) {
                            return false;
                        }
                    }
                }
                for o in &self.solids {
                    match &o.shape {
                        Shape::Box { lo, hi } => {
                            if inside(&o.shape, p, tol)
                                && [u, v].iter().any(|&a| !stays(a, lo[a]) || !stays(a, hi[a]))
                            {
                                return false;
                            }
                        }
                        Shape::Cyl { axis, c, r, lo, hi } => {
                            let (x, y) = others(*axis);
                            let rho = (p[x] - c[0]).hypot(p[y] - c[1]);
                            if (rho - r).abs() <= 1e3 * tol
                                && p[*axis] >= lo - tol
                                && p[*axis] <= hi + tol
                            {
                                return false;
                            }
                        }
                        Shape::Prism { .. } | Shape::Loft { .. } => {
                            if inside(&o.shape, p, tol) {
                                return false;
                            }
                        }
                    }
                }
                if self.lumped.iter().any(|l| l.holds(p, tol)) {
                    return false;
                }
                // Not off an upright sheet, nor off another one's outline.
                for o in self.sheets.iter().filter(|o| !std::ptr::eq(*o, s)) {
                    if !on_sheet(o, p, tol) {
                        continue;
                    }
                    let kept = if o.axis != s.axis {
                        on_sheet(o, q, tol)
                    } else {
                        let e = [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]];
                        e.iter().all(|e| {
                            let mut w = p;
                            w[u] += 1e3 * tol * e[0];
                            w[v] += 1e3 * tol * e[1];
                            on_sheet(o, w, tol)
                        })
                    };
                    if !kept {
                        return false;
                    }
                }
                let ts = &near[&n];
                let far = |m: u32| {
                    let e = sub(mesh.nodes[m as usize], p);
                    dot(e, e).sqrt()
                };
                let least = (ts.iter())
                    .flat_map(|&ti| mesh.tets[ti as usize])
                    .filter(|&m| m != n)
                    .map(far)
                    .fold(f64::MAX, f64::min);
                if (q[u] - p[u]).hypot(q[v] - p[v]) > 0.5 * least {
                    return false;
                }
                let ok = ts.iter().all(|&ti| {
                    let t = mesh.tets[ti as usize];
                    let before = signed_vol(tet_nodes(mesh, &t));
                    let mut pts = tet_nodes(mesh, &t);
                    for (k, &m) in t.iter().enumerate() {
                        if m == n {
                            pts[k] = q;
                        }
                    }
                    let after = signed_vol(pts);
                    after * before > 0.0 && after.abs() >= 0.1 * before.abs()
                });
                if ok {
                    mesh.nodes[n as usize] = q;
                }
                ok
            };
            let flat = |mesh: &Mesh, n: u32| {
                let p = mesh.nodes[n as usize];
                [p[u], p[v]]
            };
            let nodes: Vec<u32> = {
                let mut k: Vec<u32> = near.keys().copied().collect();
                k.sort_unstable();
                k
            };
            if s.disc.is_none() {
                for &c in &s.poly {
                    let far = |n: u32| {
                        let q = flat(mesh, n);
                        (q[0] - c[0]).hypot(q[1] - c[1])
                    };
                    let first = nodes.iter().min_by(|&&a, &&b| far(a).total_cmp(&far(b)));
                    if let Some(&n) = first.filter(|&&n| far(n) > tol) {
                        moved += shift(mesh, n, c) as usize;
                    }
                }
            }
            // Twice: a crossing whose nearer end could not go may be met
            // from the other end once its neighbours have moved.
            for round in 0..2 {
                let mut want: Vec<(f64, u32, [f64; 2])> = Vec::new();
                for &(a, b) in &edges {
                    let (pa, pb) = (mesh.nodes[a as usize], mesh.nodes[b as usize]);
                    if on_sheet(s, pa, tol) == on_sheet(s, pb, tol) {
                        continue;
                    }
                    let (fa, fb) = (foot([pa[u], pa[v]]), foot([pb[u], pb[v]]));
                    if fa.1 <= 1e2 * tol || fb.1 <= 1e2 * tol {
                        continue;
                    }
                    let (one, two) = ((fa.1, a, fa.0), (fb.1, b, fb.0));
                    let (one, two) = if fa.1 <= fb.1 { (one, two) } else { (two, one) };
                    want.push(if round == 0 { one } else { two });
                }
                want.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                want.dedup_by_key(|w| w.1);
                for (_, n, q) in want {
                    moved += shift(mesh, n, q) as usize;
                }
            }
        }
        moved
    }

    /// Round metal and dielectric on its true surface: the nodes between a
    /// cylinder's inside and outside tetrahedra (by centre) move radially
    /// onto its radius, as HFSS facets a curved face. On the grid alone a
    /// cylinder is a staircase: a 74.2 ohm coax (0.5 / 3 mm, PTFE) read
    /// 76.0 ohm at 213k unknowns and 76.9 at 24k, +2.5% however fine.
    /// A node stays put on a box face the move would leave, when the move
    /// is over half its shortest edge, or when it would flip or flatten a
    /// tetrahedron (to under a tenth of its volume). Run after every
    /// refinement too: the midpoints of chords on the surface fall inside.
    /// TRACE_FEM_NOSNAP=1 turns it off.
    pub fn snap_round(&self, mesh: &mut Mesh) -> usize {
        if std::env::var_os("TRACE_FEM_NOSNAP").is_some() {
            return 0;
        }
        let flat = self.snap_sheets(mesh);
        if flat > 0 && std::env::var_os("TRACE_FEM_MESH").is_some() {
            eprintln!("  sheet edges: {flat} nodes snapped");
        }
        let cyls: Vec<(usize, [f64; 2], f64, f64, f64)> = self
            .solids
            .iter()
            .filter_map(|s| match s.shape {
                Shape::Cyl { axis, c, r, lo, hi } => Some((axis, c, r, lo, hi)),
                _ => None,
            })
            .collect();
        // Each cylinder's index among the solids, and the boxes after it
        // (later solids win: a castellation cut flush by air beside the
        // part has no surface there, and the part's flat side must stay).
        let cyl_at: Vec<usize> = self
            .solids
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s.shape, Shape::Cyl { .. }))
            .map(|(k, _)| k)
            .collect();
        let carved = |ci: usize, p: [f64; 3]| {
            self.solids[cyl_at[ci] + 1..]
                .iter()
                .any(|o| matches!(o.shape, Shape::Box { .. }) && inside(&o.shape, p, self.tol()))
        };
        if cyls.is_empty() {
            return 0;
        }
        let tol = self.tol();
        let nn = mesh.nodes.len();
        let cent: Vec<[f64; 3]> = mesh
            .tets
            .iter()
            .map(|t| {
                let p = tet_nodes(mesh, t);
                scale(add(add(p[0], p[1]), add(p[2], p[3])), 0.25)
            })
            .collect();
        // Per node: the cylinder it borders (index, |rho - r|), if any.
        let mut best: Vec<Option<(usize, f64)>> = vec![None; nn];
        let mut state = vec![0u8; nn];
        for (ci, &(axis, c, r, lo, hi)) in cyls.iter().enumerate() {
            let (u, v) = others(axis);
            state.iter_mut().for_each(|s| *s = 0);
            let mut touched = Vec::new();
            for (ti, t) in mesh.tets.iter().enumerate() {
                let q = cent[ti];
                // Near this cylinder at all (its nodes within the box).
                let near = t.iter().any(|&n| {
                    let p = mesh.nodes[n as usize];
                    (p[u] - c[0]).abs() <= 2.0 * r + tol
                        && (p[v] - c[1]).abs() <= 2.0 * r + tol
                        && p[axis] >= lo - tol
                        && p[axis] <= hi + tol
                });
                if !near {
                    continue;
                }
                let ins = q[axis] >= lo && q[axis] <= hi && (q[u] - c[0]).hypot(q[v] - c[1]) < r;
                let bit = if ins { 1 } else { 2 };
                for &n in t {
                    if state[n as usize] == 0 {
                        touched.push(n as usize);
                    }
                    state[n as usize] |= bit;
                }
            }
            for n in touched {
                if state[n] != 3 {
                    continue;
                }
                let p = mesh.nodes[n];
                if p[axis] < lo - tol || p[axis] > hi + tol {
                    continue;
                }
                let rho = (p[u] - c[0]).hypot(p[v] - c[1]);
                let d = (rho - r).abs();
                if rho < 1e-12 * r.max(1e-12) || d <= tol {
                    continue;
                }
                if carved(ci, p) {
                    continue;
                }
                // Not a node of a lumped port: moved, the port's edge left
                // the metal it ends on (an SMA's port reaching 0.15 mm into
                // its shell pulled onto the PTFE's radius: the feed read
                // open, S11 0 dB, in any start mesh built coarse).
                if self.lumped.iter().any(|l| l.holds(p, tol)) {
                    continue;
                }
                if best[n].is_none_or(|b| d < b.1) {
                    best[n] = Some((ci, d));
                }
            }
        }
        let cand: Vec<usize> = (0..nn).filter(|&n| best[n].is_some()).collect();
        if cand.is_empty() {
            return 0;
        }
        let mut inc: HashMap<usize, Vec<usize>> = cand.iter().map(|&n| (n, Vec::new())).collect();
        for (ti, t) in mesh.tets.iter().enumerate() {
            for &n in t {
                if let Some(l) = inc.get_mut(&(n as usize)) {
                    l.push(ti);
                }
            }
        }
        let mut moved = 0;
        for n in cand {
            let (ci, d) = best[n].unwrap();
            let (axis, c, r, _, _) = cyls[ci];
            let (u, v) = others(axis);
            let p = mesh.nodes[n];
            // On a box face whose normal is not the axis: the move leaves it.
            if [u, v]
                .iter()
                .any(|&a| (p[a] - self.lo[a]).abs() < tol || (p[a] - self.hi[a]).abs() < tol)
            {
                continue;
            }
            let ts = &inc[&n];
            let mut emin = f64::MAX;
            for &ti in ts {
                for &m in &mesh.tets[ti] {
                    if m as usize != n {
                        let e = sub(mesh.nodes[m as usize], p);
                        emin = emin.min(dot(e, e).sqrt());
                    }
                }
            }
            if d > 0.5 * emin {
                continue;
            }
            let rho = (p[u] - c[0]).hypot(p[v] - c[1]);
            let mut q = p;
            q[u] = c[0] + (p[u] - c[0]) * r / rho;
            q[v] = c[1] + (p[v] - c[1]) * r / rho;
            let ok = ts.iter().all(|&ti| {
                let t = mesh.tets[ti];
                let before = signed_vol(tet_nodes(mesh, &t));
                let mut pts = tet_nodes(mesh, &t);
                for (k, &m) in t.iter().enumerate() {
                    if m as usize == n {
                        pts[k] = q;
                    }
                }
                let after = signed_vol(pts);
                after * before > 0.0 && after.abs() >= 0.1 * before.abs()
            });
            if ok {
                mesh.nodes[n] = q;
                moved += 1;
            }
        }
        if std::env::var_os("TRACE_FEM_MESH").is_some() {
            eprintln!("  round surfaces: {moved} nodes snapped");
        }
        moved
    }
}

fn point_in_poly(v: &[[f64; 2]], p: [f64; 2], tol: f64) -> bool {
    if crate::fdtd::point_in(v, p) {
        return true;
    }
    (0..v.len()).any(|i| crate::fdtd::seg_dist(p, v[i], v[(i + 1) % v.len()]) <= tol)
}

pub(crate) fn on_sheet(s: &Sheet, p: [f64; 3], tol: f64) -> bool {
    if (p[s.axis] - s.at).abs() > tol {
        return false;
    }
    let (u, v) = others(s.axis);
    let q = [p[u], p[v]];
    if let Some((c, r)) = s.disc {
        return (q[0] - c[0]).hypot(q[1] - c[1]) <= r + tol;
    }
    point_in_poly(&s.poly, q, tol)
        && s.holes
            .iter()
            .all(|(a, b, r)| crate::fdtd::seg_dist(q, *a, *b) >= r - tol)
}

/// A grid of tetrahedra on these lines, every node then moved to where `to`
/// puts it: lines that bend along a coupler's strips have their edges on
/// the nodes, and halving an edge keeps them there.
pub fn grid_warped(x: &[f64], y: &[f64], z: &[f64], to: impl Fn([f64; 3]) -> [f64; 3]) -> Mesh {
    let mut m = kuhn(x, y, z);
    m.nodes.iter_mut().for_each(|p| *p = to(*p));
    m
}

/// Kuhn's split of a graded grid into tetrahedra.
fn kuhn(x: &[f64], y: &[f64], z: &[f64]) -> Mesh {
    let (nx, ny, nz) = (x.len(), y.len(), z.len());
    let id = |i: usize, j: usize, k: usize| (i + nx * (j + ny * k)) as u32;
    let mut nodes = Vec::with_capacity(nx * ny * nz);
    for k in 0..nz {
        for j in 0..ny {
            for i in 0..nx {
                nodes.push([x[i], y[j], z[k]]);
            }
        }
    }
    let mut tets = Vec::new();
    let perms = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for k in 0..nz - 1 {
        for j in 0..ny - 1 {
            for i in 0..nx - 1 {
                for p in perms {
                    let mut c = [i, j, k];
                    let mut t = [id(c[0], c[1], c[2]); 4];
                    for (s, &a) in p.iter().enumerate() {
                        c[a] += 1;
                        t[s + 1] = id(c[0], c[1], c[2]);
                    }
                    tets.push(t);
                }
            }
        }
    }
    Mesh {
        nodes,
        tets,
        short: false,
    }
}

fn ekey(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

const LOCAL_EDGES: [(usize, usize); 6] = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];

impl Mesh {
    fn len2(&self, e: (u32, u32)) -> f64 {
        let d = sub(self.nodes[e.1 as usize], self.nodes[e.0 as usize]);
        dot(d, d)
    }

    fn longest(&self, t: &[u32; 4]) -> (u32, u32) {
        let mut best = ekey(t[0], t[1]);
        let mut bl = self.len2(best);
        for (a, b) in LOCAL_EDGES {
            let e = ekey(t[a], t[b]);
            let l = self.len2(e);
            if l > bl || (l == bl && e < best) {
                best = e;
                bl = l;
            }
        }
        best
    }

    /// Longest-edge bisection of the marked tetrahedra, then of every
    /// tetrahedron left with a split edge, until the mesh conforms.
    pub fn refine(&mut self, marked: &[bool], edges: &[(u32, u32)]) {
        self.refine_with(marked, edges, false);
    }

    /// `refine`; `local` closes on split edges already there where it can
    /// (see below): the starting mesh's grading about pads and traces,
    /// which would otherwise run through every layer. The passes keep the
    /// longest-edge closure: its shapes stay better (a stripline's S11
    /// 0.12 with local closure in the passes against 0.05).
    fn refine_with(&mut self, marked: &[bool], edges: &[(u32, u32)], local: bool) {
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
        for &e in edges {
            let e = ekey(e.0, e.1);
            if !mids.contains_key(&e) {
                let p = scale(add(self.nodes[e.0 as usize], self.nodes[e.1 as usize]), 0.5);
                self.nodes.push(p);
                mids.insert(e, (self.nodes.len() - 1) as u32);
            }
        }
        let mid = |m: &mut Mesh, e: (u32, u32), mids: &mut HashMap<(u32, u32), u32>| -> u32 {
            *mids.entry(e).or_insert_with(|| {
                let p = scale(add(m.nodes[e.0 as usize], m.nodes[e.1 as usize]), 0.5);
                m.nodes.push(p);
                (m.nodes.len() - 1) as u32
            })
        };
        let tets = std::mem::take(&mut self.tets);
        let mut cur = Vec::with_capacity(tets.len() * 2);
        for (i, t) in tets.into_iter().enumerate() {
            if marked.get(i).copied().unwrap_or(false) {
                let e = self.longest(&t);
                let m = mid(self, e, &mut mids);
                let (a, b) = split(t, e, m);
                cur.push(a);
                cur.push(b);
            } else {
                cur.push(t);
            }
        }
        loop {
            let mut changed = false;
            let mut next = Vec::with_capacity(cur.len() + cur.len() / 8);
            for t in cur {
                // Close on a split edge it already has when that edge is
                // at least half its longest: no new node, so the closure
                // stays local (longest-edge closure in a stack of thin
                // layers runs through every layer). Else its longest edge.
                let mut hang: Option<((u32, u32), f64)> = None;
                for &(a, b) in &LOCAL_EDGES {
                    let e = ekey(t[a], t[b]);
                    if mids.contains_key(&e) {
                        let l = self.len2(e);
                        if hang.is_none_or(|h| l > h.1 || (l == h.1 && e < h.0)) {
                            hang = Some((e, l));
                        }
                    }
                }
                if let Some((he, hl)) = hang {
                    let long = self.longest(&t);
                    let e = if local && hl >= 0.25 * self.len2(long) {
                        he
                    } else {
                        long
                    };
                    let m = mid(self, e, &mut mids);
                    let (a, b) = split(t, e, m);
                    next.push(a);
                    next.push(b);
                    changed = true;
                } else {
                    next.push(t);
                }
            }
            cur = next;
            if !changed {
                break;
            }
        }
        self.tets = cur;
    }
}

/// A box where the starting mesh's cells must be no wider than `h`
/// across the plane normal to `axis`.
struct Feature {
    axis: usize,
    lo: [f64; 3],
    hi: [f64; 3],
    h: f64,
    /// A sheet's outline (in its plane's axes): only the tetrahedra that
    /// reach it, not its whole box.
    poly: Option<Vec<[f64; 2]>>,
    /// 0 first (the driven nets), then 1 while the budget lasts.
    pri: u8,
}

impl Mesh {
    /// Bisects the tetrahedra in each feature's box that are wider than
    /// its `h` (across its plane, by their widest edge there) until none
    /// is, or the mesh would pass `max_tets`.
    /// False when the driven nets' features (`pri` 0) did not all fit.
    /// `max_rest` caps the second round (`pri` 1), never below where the
    /// first left the mesh.
    fn refine_about(
        &mut self,
        feats: &[Feature],
        max_tets: usize,
        max_rest: usize,
        log: bool,
    ) -> bool {
        // The driven copper and the ports always get room to be resolved,
        // even when the coarsest grid the box allows is over the budget
        // already (an antenna in a PML: its feed gap stayed one cell and
        // read open, S11 0 dB).
        let start = self.tets.len();
        for pri in 0..2u8 {
            let fs: Vec<&Feature> = feats.iter().filter(|f| f.pri <= pri).collect();
            if fs.is_empty() {
                continue;
            }
            let cap = if pri == 0 {
                max_tets.max(start + start / 2)
            } else {
                max_rest.max(self.tets.len())
            };
            if !self.refine_rounds(&fs, cap, log) {
                return pri > 0;
            }
        }
        true
    }

    /// Splits every edge longer than `most`, in rounds, while the mesh
    /// stays within `cap` tetrahedra.
    fn no_longer(&mut self, most: f64, cap: usize) {
        for _ in 0..40 {
            let mut edges: Vec<((u32, u32), f64)> = Vec::new();
            for t in &self.tets {
                let long = LOCAL_EDGES
                    .iter()
                    .map(|&(a, b)| ekey(t[a], t[b]))
                    .map(|e| (e, self.len2(e)))
                    .max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0)))
                    .unwrap();
                if long.1 > most * most {
                    edges.push(long);
                }
            }
            if edges.is_empty() {
                return;
            }
            edges.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            edges.dedup_by_key(|e| e.0);
            let edges: Vec<(u32, u32)> = edges.into_iter().map(|e| e.0).collect();
            let before = (self.nodes.len(), self.tets.clone());
            self.refine_with(&[], &edges, true);
            if self.tets.len() > cap {
                self.nodes.truncate(before.0);
                self.tets = before.1;
                return;
            }
        }
    }

    /// Rounds of `refine_about` on these features; false when the budget
    /// ran out first.
    fn refine_rounds(&mut self, feats: &[&Feature], max_tets: usize, log: bool) -> bool {
        for round in 0..60 {
            let mut edges = Vec::new();
            for t in &self.tets {
                let p = [
                    self.nodes[t[0] as usize],
                    self.nodes[t[1] as usize],
                    self.nodes[t[2] as usize],
                    self.nodes[t[3] as usize],
                ];
                let mut lo = p[0];
                let mut hi = p[0];
                for q in &p[1..] {
                    for a in 0..3 {
                        lo[a] = lo[a].min(q[a]);
                        hi[a] = hi[a].max(q[a]);
                    }
                }
                // The finest feature this tetrahedron meets, and its axis.
                let mut need: Option<(f64, usize)> = None;
                for f in feats {
                    if !(0..3).all(|a| lo[a] <= f.hi[a] && hi[a] >= f.lo[a]) {
                        continue;
                    }
                    let (u, v) = others(f.axis);
                    let wide = (hi[u] - lo[u]).max(hi[v] - lo[v]);
                    if wide <= 1.01 * f.h || need.is_some_and(|n| f.h >= n.0) {
                        continue;
                    }
                    if let Some(poly) = &f.poly {
                        // Near the outline: its centre within half the
                        // box's diagonal of it.
                        let c = [(lo[u] + hi[u]) / 2.0, (lo[v] + hi[v]) / 2.0];
                        let rad = 0.5 * (hi[u] - lo[u]).hypot(hi[v] - lo[v]);
                        if !point_in_poly(poly, c, rad) {
                            continue;
                        }
                    }
                    need = Some((f.h, f.axis));
                }
                let Some((fh, ax)) = need else { continue };
                // Split the edge widest across the feature's plane.
                let (u, v) = others(ax);
                let mut best = (ekey(t[0], t[1]), -1.0);
                for (a, b) in LOCAL_EDGES {
                    let d = sub(p[b], p[a]);
                    let l = d[u] * d[u] + d[v] * d[v];
                    let e = ekey(t[a], t[b]);
                    if l > best.1 || (l == best.1 && e < best.0) {
                        best = (e, l);
                    }
                }
                let (u2, v2) = others(ax);
                let wide = (hi[u2] - lo[u2]).max(hi[v2] - lo[v2]);
                edges.push((best.0, wide / fh));
            }
            if edges.is_empty() {
                return true;
            }
            // Coarsest first (by how far each is from its size), so a
            // round cut short for the budget still does the most good.
            edges.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
            let mut seen = std::collections::HashSet::new();
            let edges: Vec<(u32, u32)> = edges
                .into_iter()
                .filter(|e| seen.insert(e.0))
                .map(|e| e.0)
                .collect();
            let before = (self.nodes.len(), self.tets.clone());
            self.refine_with(&[], &edges, true);
            // Over the budget: the coarsest half, then a quarter...
            let mut take = edges.len();
            while self.tets.len() > max_tets && take > edges.len() / 64 + 1 {
                take /= 2;
                self.nodes.truncate(before.0);
                self.tets = before.1.clone();
                self.refine_with(&[], &edges[..take], true);
            }
            if log {
                eprintln!(
                    "  refine about pads and vias {}: {} edges split, {} tetrahedra",
                    round + 1,
                    edges.len(),
                    self.tets.len()
                );
            }
            if self.tets.len() > max_tets {
                self.nodes.truncate(before.0);
                self.tets = before.1;
                if log {
                    eprintln!("  (over {max_tets}: kept the last round)");
                }
                return false;
            }
            if take < edges.len() {
                if log {
                    eprintln!(
                        "  (budget: {take} of {} edges in the last round)",
                        edges.len()
                    );
                }
                return false;
            }
        }
        true
    }
}

/// The edges of `mesh` that are one of `seeds` (an edge on a port face, with
/// the port's axis) moved along that axis: the same edge all along the line
/// behind the port. Refining these rather than the port's own edges keeps
/// a uniform line uniform. Refined at its ends only, the line's impedance
/// on the mesh steps there and each step reflects (a plain microstrip read
/// S11 -25 dB that way, -47 dB on an even mesh of any density).
///
/// Each seed carries the stretch along its axis that its line runs (from
/// `port_run`): past the line's end the column would only fill air (an
/// antenna's feed ends in a patch; the column through the whole box took
/// most of the unknowns and left the patch's edges coarse).
fn along_axis(mesh: &Mesh, seeds: &[Seed], tol: f64) -> Vec<(u32, u32)> {
    if seeds.is_empty() {
        return Vec::new();
    }
    let q = 1.0 / (tol * 10.0);
    let key2 = |p: [f64; 3], axis: usize| -> [i64; 2] {
        let (u, w) = others(axis);
        [(p[u] * q).round() as i64, (p[w] * q).round() as i64]
    };
    let pair = |a: [i64; 2], b: [i64; 2]| if a <= b { (a, b) } else { (b, a) };
    type Key = (usize, ([i64; 2], [i64; 2]));
    let mut want: std::collections::HashMap<Key, (f64, f64)> = std::collections::HashMap::new();
    let mut axes: Vec<usize> = Vec::new();
    for &((a, b), axis, (lo, hi)) in seeds {
        let (pa, pb) = (mesh.nodes[a as usize], mesh.nodes[b as usize]);
        let r = want
            .entry((axis, pair(key2(pa, axis), key2(pb, axis))))
            .or_insert((lo, hi));
        *r = (r.0.min(lo), r.1.max(hi));
        if !axes.contains(&axis) {
            axes.push(axis);
        }
    }
    let mut seen: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    let mut out = Vec::new();
    for t in &mesh.tets {
        for i in 0..4 {
            for j in i + 1..4 {
                let e = ekey(t[i], t[j]);
                if !seen.insert(e) {
                    continue;
                }
                let (pa, pb) = (mesh.nodes[e.0 as usize], mesh.nodes[e.1 as usize]);
                for &axis in &axes {
                    if (pa[axis] - pb[axis]).abs() >= tol {
                        continue;
                    }
                    if let Some(&(lo, hi)) = want.get(&(axis, pair(key2(pa, axis), key2(pb, axis))))
                    {
                        if pa[axis] >= lo - tol && pa[axis] <= hi + tol {
                            out.push(e);
                            break;
                        }
                    }
                }
            }
        }
    }
    out
}

/// A port-face edge to refine along the port's axis, over a stretch.
type Seed = ((u32, u32), usize, (f64, f64));

/// The stretch along `port`'s axis that its line runs: from the port's
/// face to the far end of the driven copper (sheets, conductor solids)
/// that starts on the face inside the port's rectangle. The whole box when
/// none does (a waveguide's TE10 port).
fn port_run(model: &Model, port: &Port) -> (f64, f64) {
    let ax = port.axis;
    let (lo, hi) = (model.lo[ax], model.hi[ax]);
    let face = if port.high { hi } else { lo };
    let nets: Vec<u32> = match port.mode {
        Mode::Tem { signal } => vec![signal],
        Mode::Diff { plus, minus } => vec![plus, minus],
        Mode::Te10 => return (lo, hi),
    };
    let tol = 1e-6 * (hi - lo).abs().max(1e-12);
    let (u, w) = others(ax);
    let lateral = |a: [f64; 2], b: [f64; 2]| {
        // a, b: the shape's (min, max) in axes u and w.
        a[0] <= port.hi[0] + tol
            && b[0] >= port.lo[0] - tol
            && a[1] <= port.hi[1] + tol
            && b[1] >= port.lo[1] - tol
    };
    let mut far = face;
    let mut any = false;
    let mut take = |s: f64, e: f64| {
        if (s - face).abs() <= tol || (e - face).abs() <= tol || (s < face && e > face) {
            any = true;
            far = if port.high { far.min(s) } else { far.max(e) };
        }
    };
    for sh in &model.sheets {
        if !nets.contains(&sh.net) || sh.axis == ax {
            continue;
        }
        let pts: Vec<[f64; 2]> = match sh.disc {
            Some((c, r)) => vec![[c[0] - r, c[1] - r], [c[0] + r, c[1] + r]],
            None => sh.poly.clone(),
        };
        // The sheet's own axes are others(sh.axis); map them to 3D.
        let (su, sw) = others(sh.axis);
        let mut mn = [f64::INFINITY; 3];
        let mut mx = [f64::NEG_INFINITY; 3];
        for p in &pts {
            for (k, v) in [(su, p[0]), (sw, p[1])] {
                mn[k] = mn[k].min(v);
                mx[k] = mx[k].max(v);
            }
        }
        mn[sh.axis] = sh.at;
        mx[sh.axis] = sh.at;
        if lateral([mn[u], mn[w]], [mx[u], mx[w]]) {
            take(mn[ax], mx[ax]);
        }
    }
    for so in &model.solids {
        let Fill::Pec { net } = so.fill else { continue };
        if !nets.contains(&net) {
            continue;
        }
        let (mn, mx) = bounds(&so.shape);
        if lateral([mn[u], mn[w]], [mx[u], mx[w]]) {
            take(mn[ax], mx[ax]);
        }
    }
    if !any {
        return (lo, hi);
    }
    if port.high {
        (far, hi)
    } else {
        (lo, far)
    }
}

fn split(t: [u32; 4], e: (u32, u32), m: u32) -> ([u32; 4], [u32; 4]) {
    let mut a = t;
    let mut b = t;
    for k in 0..4 {
        if t[k] == e.1 {
            a[k] = m;
        }
        if t[k] == e.0 {
            b[k] = m;
        }
    }
    (a, b)
}

// ---------------------------------------------------------------- FEM

struct Geo {
    /// Gradients of the barycentric coordinates.
    g: [[f64; 3]; 4],
    vol: f64,
}

fn tet_geo(p: [[f64; 3]; 4]) -> Geo {
    let a = sub(p[1], p[0]);
    let b = sub(p[2], p[0]);
    let c = sub(p[3], p[0]);
    let det = dot(a, cross(b, c));
    // Rows of the inverse of [a b c] (columns).
    let r1 = scale(cross(b, c), 1.0 / det);
    let r2 = scale(cross(c, a), 1.0 / det);
    let r3 = scale(cross(a, b), 1.0 / det);
    let r0 = scale(add(add(r1, r2), r3), -1.0);
    Geo {
        g: [r0, r1, r2, r3],
        vol: det.abs() / 6.0,
    }
}

/// Whitney function of local edge (i, j) at barycentric point `l`.
fn whitney(g: &[[f64; 3]], l: &[f64], i: usize, j: usize) -> [f64; 3] {
    sub(scale(g[j], l[i]), scale(g[i], l[j]))
}

/// Local faces of a sorted tetrahedron (node positions, increasing).
const LOCAL_FACES: [(usize, usize, usize); 4] = [(0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3)];

/// What a basis function hangs on: kind (0 Whitney, 1 edge gradient,
/// 2 and 3 the two face functions) and its global nodes.
type Key = (u8, [u32; 3]);

/// The basis functions' keys for a sorted tetrahedron.
fn keys(s: &[u32; 4], order: usize) -> Vec<Key> {
    let mut k = Vec::with_capacity(20);
    for (a, b) in LOCAL_EDGES {
        k.push((0, [s[a], s[b], u32::MAX]));
    }
    if order >= 2 {
        for (a, b) in LOCAL_EDGES {
            k.push((1, [s[a], s[b], u32::MAX]));
        }
        for (a, b, c) in LOCAL_FACES {
            k.push((2, [s[a], s[b], s[c]]));
            k.push((3, [s[a], s[b], s[c]]));
        }
    }
    k
}

/// Basis values and curls at barycentric point `l` (same order as `keys`).
/// Order 2 is the hierarchical mixed-order second-order set (Webb):
/// Whitney, the gradients of λiλj, and on each face (i, j, k) λk·Nij and
/// λi·Njk; 20 functions, full second order in the curl-conforming sense.
fn basis(g: &[[f64; 3]; 4], l: &[f64; 4], order: usize, out: &mut Vec<([f64; 3], [f64; 3])>) {
    out.clear();
    for (i, j) in LOCAL_EDGES {
        out.push((whitney(g, l, i, j), scale(cross(g[i], g[j]), 2.0)));
    }
    if order >= 2 {
        for (i, j) in LOCAL_EDGES {
            out.push((add(scale(g[j], l[i]), scale(g[i], l[j])), [0.0; 3]));
        }
        let face_fn = |k: usize, i: usize, j: usize| -> ([f64; 3], [f64; 3]) {
            let n = whitney(g, l, i, j);
            let c = add(cross(g[k], n), scale(cross(g[i], g[j]), 2.0 * l[k]));
            (scale(n, l[k]), c)
        };
        for (a, b, c) in LOCAL_FACES {
            out.push(face_fn(c, a, b));
            out.push(face_fn(a, b, c));
        }
    }
}

/// True when the function with key `k` has a tangential part on the face
/// with (sorted) nodes `f`.
fn on_face(k: &Key, f: &[u32; 3]) -> bool {
    match k.0 {
        0 | 1 => f.contains(&k.1[0]) && f.contains(&k.1[1]),
        _ => k.1 == *f,
    }
}

const KA: f64 = 0.585_410_196_624_968_5;
const KB: f64 = 0.138_196_601_125_010_5;
/// Degree-2 tetrahedron rule: (barycentrics, weight share).
const Q_TET2: [([f64; 4], f64); 4] = [
    ([KA, KB, KB, KB], 0.25),
    ([KB, KA, KB, KB], 0.25),
    ([KB, KB, KA, KB], 0.25),
    ([KB, KB, KB, KA], 0.25),
];

/// Degree-4 tetrahedron rule (Keast, 11 points).
fn q_tet4() -> Vec<([f64; 4], f64)> {
    let mut q = vec![([0.25; 4], -0.013_155_555_555_555_6 * 6.0)];
    let (a, b) = (0.071_428_571_428_571_4, 0.785_714_285_714_286);
    for k in 0..4 {
        let mut l = [a; 4];
        l[k] = b;
        q.push((l, 0.007_622_222_222_222_22 * 6.0));
    }
    let (c, d) = (0.399_403_576_166_799, 0.100_596_423_833_201);
    for (i, j) in LOCAL_EDGES {
        let mut l = [d; 4];
        l[i] = c;
        l[j] = c;
        q.push((l, 0.024_888_888_888_888_9 * 6.0));
    }
    q
}

/// Degree-4 triangle rule (Dunavant, 6 points).
const Q_TRI4: [([f64; 3], f64); 6] = [
    (
        [
            0.108_103_018_168_070,
            0.445_948_490_915_965,
            0.445_948_490_915_965,
        ],
        0.223_381_589_678_011,
    ),
    (
        [
            0.445_948_490_915_965,
            0.108_103_018_168_070,
            0.445_948_490_915_965,
        ],
        0.223_381_589_678_011,
    ),
    (
        [
            0.445_948_490_915_965,
            0.445_948_490_915_965,
            0.108_103_018_168_070,
        ],
        0.223_381_589_678_011,
    ),
    (
        [
            0.816_847_572_980_459,
            0.091_576_213_509_771,
            0.091_576_213_509_771,
        ],
        0.109_951_743_655_322,
    ),
    (
        [
            0.091_576_213_509_771,
            0.816_847_572_980_459,
            0.091_576_213_509_771,
        ],
        0.109_951_743_655_322,
    ),
    (
        [
            0.091_576_213_509_771,
            0.091_576_213_509_771,
            0.816_847_572_980_459,
        ],
        0.109_951_743_655_322,
    ),
];

/// A boundary face: its sorted nodes, the tetrahedron behind it and which
/// of the tetrahedron's (sorted) nodes they are.
#[derive(Clone, Copy)]
struct BFace {
    f: [u32; 3],
    tet: usize,
    local: [usize; 3],
}

struct Assembled {
    /// Each tet's node indices, sorted (so local edges point up in index).
    tets: Vec<[u32; 4]>,
    eps: Vec<c64>,
    /// Tetrahedra in a PML (their centre).
    pml: Vec<bool>,
    /// Global unknown per local basis function, None where it is PEC.
    dof: Vec<Vec<Option<u32>>>,
    n: usize,
    order: usize,
    ports: Vec<PortMesh>,
    /// Radiation faces and their wavenumber.
    rad: Vec<(BFace, f64)>,
}

struct PortMesh {
    tris: Vec<BFace>,
    /// The mode's tangential field at each triangle's quadrature points,
    /// and the shape of n x H (for a quasi-TEM line: the field without
    /// the dielectrics; for a waveguide the same as e).
    e: Vec<[[f64; 3]; 6]>,
    e0: Vec<[[f64; 3]; 6]>,
    /// ∫ e·e0.
    ee0: f64,
    info: PortInfo,
    /// sqrt(2 x power) for unit mode amplitude.
    norm: f64,
    /// Relative gap between the port Z0 on the mesh's own triangles and
    /// on the fine 2D solve (0 for a waveguide).
    gap: f64,
    /// ∫ e·e.
    ee: f64,
    /// The 2D solve's error at each triangle.
    err: Vec<f64>,
}

/// Triangle: unit normal (from the vertex order), area and surface
/// gradients of the barycentrics.
fn tri_geo(p: [[f64; 3]; 3]) -> ([f64; 3], f64, [[f64; 3]; 3]) {
    let nn = cross(sub(p[1], p[0]), sub(p[2], p[0]));
    let a2 = dot(nn, nn).sqrt();
    let n = scale(nn, 1.0 / a2);
    let mut g = [[0.0; 3]; 3];
    for i in 0..3 {
        g[i] = scale(cross(n, sub(p[(i + 2) % 3], p[(i + 1) % 3])), 1.0 / a2);
    }
    (n, a2 / 2.0, g)
}

const TRI_EDGES: [(usize, usize); 3] = [(0, 1), (0, 2), (1, 2)];

fn face_nodes(mesh: &Mesh, f: &[u32; 3]) -> [[f64; 3]; 3] {
    [
        mesh.nodes[f[0] as usize],
        mesh.nodes[f[1] as usize],
        mesh.nodes[f[2] as usize],
    ]
}

fn tet_nodes(mesh: &Mesh, s: &[u32; 4]) -> [[f64; 3]; 4] {
    [
        mesh.nodes[s[0] as usize],
        mesh.nodes[s[1] as usize],
        mesh.nodes[s[2] as usize],
        mesh.nodes[s[3] as usize],
    ]
}

fn assemble_mesh(
    model: &Model,
    mesh: &Mesh,
    f_ghz: f64,
    order: usize,
) -> Result<Assembled, String> {
    let model = &*model.at_freq(f_ghz);
    let tol = model.tol();
    let k0 = 2.0 * std::f64::consts::PI * f_ghz * 1e9 / C0;
    let mut tets = Vec::with_capacity(mesh.tets.len());
    let mut eps = Vec::with_capacity(mesh.tets.len());
    let mut pml = Vec::with_capacity(mesh.tets.len());
    let mut is_pec_tet = Vec::with_capacity(mesh.tets.len());
    for t in &mesh.tets {
        let mut s = *t;
        s.sort_unstable();
        let p = tet_nodes(mesh, &s);
        let c = scale(add(add(p[0], p[1]), add(p[2], p[3])), 0.25);
        let (e, pec) = model.at(c);
        tets.push(s);
        eps.push(e);
        pml.push(model.in_pml(c));
        is_pec_tet.push(pec);
    }
    // The PEC solid (net) each node lies in or on, if any.
    let node_pec: Vec<Option<u32>> = mesh
        .nodes
        .iter()
        .map(|&p| {
            let mut net = None;
            for s in &model.solids {
                match s.fill {
                    Fill::Pec { net: n } => {
                        if inside(&s.shape, p, tol) {
                            net = Some(n);
                        }
                    }
                    // A dielectric cut out of the metal after it (a coax's
                    // PTFE in its tube) clears what lies strictly inside it
                    // across its axis; its wall and its ends stay metal.
                    // Taken as metal, a coarse tetrahedron of the tube with
                    // one corner inside the PTFE shorted it across.
                    Fill::Dielectric { .. } => {
                        let along = match s.shape {
                            Shape::Cyl { axis, .. } => axis,
                            _ => usize::MAX,
                        };
                        if net.is_some() && within_across(&s.shape, p, tol, along) {
                            net = None;
                        }
                    }
                }
            }
            net
        })
        .collect();
    let in_port = |a: usize, side: usize, m: [f64; 3]| {
        model.ports.iter().any(|pt| {
            pt.axis == a && pt.high == (side == 1) && {
                // Inside its rim, or on it where a symmetry plane cuts the
                // port in two (metal there shorted a half launch).
                let (u, w) = others(a);
                [(u, 0), (w, 1)].iter().all(|&(k, i)| {
                    let half = |s: usize, b: f64| {
                        model.walls[2 * k + s] == Wall::Magnetic && (m[k] - b).abs() < tol
                    };
                    (m[k] > pt.lo[i] + tol || half(0, model.lo[k]))
                        && (m[k] < pt.hi[i] - tol || half(1, model.hi[k]))
                })
            }
        })
    };
    // Is a set of points (an edge or a face) on a conductor surface: a
    // sheet or a PEC wall (outside the ports)? `m` is its centre.
    // Every point and the centre must be on it, so an edge from a via
    // inside a plane's hole to the plane beyond never shorts the two.
    let on_conductor = |pts: &[[f64; 3]], m: [f64; 3]| -> bool {
        // Each point on some sheet of one net in one plane, not all on the
        // same sheet: a line butted against a patch (an inset feed in its
        // notch) joins it on any mesh, not only one with a node line on the
        // seam (a coarse start mesh left the feed open, S11 near 0 dB).
        for s in &model.sheets {
            if pts.iter().all(|p| (p[s.axis] - s.at).abs() < tol) && on_sheet(s, m, tol) {
                let on_net = |p: [f64; 3]| {
                    on_sheet(s, p, tol)
                        || model.sheets.iter().any(|t| {
                            t.net == s.net
                                && t.axis == s.axis
                                && (t.at - s.at).abs() < tol
                                && on_sheet(t, p, tol)
                        })
                };
                if pts.iter().all(|&p| on_net(p)) {
                    return true;
                }
            }
        }
        for a in 0..3 {
            for (side, b) in [(0, model.lo[a]), (1, model.hi[a])] {
                if pts.iter().all(|p| (p[a] - b).abs() < tol)
                    && model.walls[2 * a + side].is_conductor()
                    && !in_port(a, side, m)
                {
                    return true;
                }
            }
        }
        false
    };
    let mut pec: HashMap<Key, bool> = HashMap::new();
    for (ti, s) in tets.iter().enumerate() {
        for k in keys(s, order) {
            let e = pec.entry(k).or_insert(false);
            // Inside a PEC solid: the keys whose nodes are all in it.
            if let Some(n) = is_pec_tet[ti] {
                if k.1
                    .iter()
                    .filter(|&&v| v != u32::MAX)
                    .all(|&v| node_pec[v as usize] == Some(n))
                {
                    *e = true;
                }
            }
        }
    }
    // Edge and face geometry tests, shared by the keys on the same nodes.
    let mut geo_pec: HashMap<[u32; 3], bool> = HashMap::new();
    for (k, v) in pec.iter_mut() {
        if *v {
            continue;
        }
        let nodes = k.1;
        *v = *geo_pec.entry(nodes).or_insert_with(|| {
            let pts: Vec<[f64; 3]> = nodes
                .iter()
                .filter(|&&n| n != u32::MAX)
                .map(|&n| mesh.nodes[n as usize])
                .collect();
            let m = scale(
                pts.iter().fold([0.0; 3], |a, p| add(a, *p)),
                1.0 / pts.len() as f64,
            );
            on_conductor(&pts, m)
        });
    }
    if std::env::var_os("TRACE_FEM_CONN").is_some() {
        conn_report(model, mesh, &pec, tol);
    }
    let mut key_dof: HashMap<Key, u32> = HashMap::new();
    let mut dof = Vec::with_capacity(tets.len());
    for s in &tets {
        let d: Vec<Option<u32>> = keys(s, order)
            .into_iter()
            .map(|k| {
                if pec[&k] {
                    None
                } else {
                    let n = key_dof.len() as u32;
                    Some(*key_dof.entry(k).or_insert(n))
                }
            })
            .collect();
        dof.push(d);
    }
    let n = key_dof.len();
    // Boundary faces.
    let mut faces: HashMap<[u32; 3], (BFace, u8)> = HashMap::new();
    for (ti, s) in tets.iter().enumerate() {
        for (a, b, c) in LOCAL_FACES {
            let bf = BFace {
                f: [s[a], s[b], s[c]],
                tet: ti,
                local: [a, b, c],
            };
            faces.entry(bf.f).or_insert((bf, 0)).1 += 1;
        }
    }
    let mut port_tris: Vec<Vec<BFace>> = vec![Vec::new(); model.ports.len()];
    let mut rad = Vec::new();
    let mut bfaces: Vec<&(BFace, u8)> = faces.values().filter(|v| v.1 == 1).collect();
    bfaces.sort_by_key(|v| v.0.f);
    for (bf, _) in bfaces {
        let p = face_nodes(mesh, &bf.f);
        let c = scale(add(add(p[0], p[1]), p[2]), 1.0 / 3.0);
        'axes: for a in 0..3 {
            for (side, b) in [(0, model.lo[a]), (1, model.hi[a])] {
                if !p.iter().all(|q| (q[a] - b).abs() < tol) {
                    continue;
                }
                let (u, w) = others(a);
                let port = model.ports.iter().position(|pt| {
                    pt.axis == a
                        && pt.high == (side == 1)
                        && c[u] > pt.lo[0]
                        && c[u] < pt.hi[0]
                        && c[w] > pt.lo[1]
                        && c[w] < pt.hi[1]
                });
                if let Some(pi) = port {
                    port_tris[pi].push(*bf);
                } else if model.walls[2 * a + side] == Wall::Radiation
                    && is_pec_tet[bf.tet].is_none()
                {
                    rad.push((*bf, k0 * eps[bf.tet].re.sqrt()));
                }
                break 'axes;
            }
        }
    }
    let mut ports = Vec::new();
    for (pi, pt) in model.ports.iter().enumerate() {
        if port_tris[pi].is_empty() {
            return Err(format!("port {} has no mesh faces", pt.name));
        }
        // A termination absorbs as the radiation walls do (k = k0 √εr of
        // the fill at each face: β of a stripline, near it on microstrip),
        // without a mode solve.
        if pt.passive {
            for bf in &port_tris[pi] {
                if is_pec_tet[bf.tet].is_none() {
                    rad.push((*bf, k0 * eps[bf.tet].re.sqrt()));
                }
            }
            continue;
        }
        ports.push(port_mode(
            model,
            mesh,
            pt,
            &port_tris[pi],
            &eps,
            &is_pec_tet,
            &node_pec,
            k0,
            tol,
            order,
        )?);
    }
    Ok(Assembled {
        tets,
        eps,
        pml,
        dof,
        n,
        order,
        ports,
        rad,
    })
}

/// Is the driven copper whole in the mesh? For each driven port's net,
/// the conductor it meets on its face (nodes joined by edges that lie on
/// one sheet, or inside one barrel) must reach another port's face or a
/// lumped port (the pin where the pair ends). A trace the mesh is too
/// coarse to hold falls apart into pieces and carries nothing (the
/// DAC39RF12 EVM SYSREF cut-out at 250k unknowns). Returns one line per
/// side that reaches nowhere; empty when every path is whole.
pub fn path_breaks(model: &Model, mesh: &Mesh) -> Vec<String> {
    let tol = model.tol();
    let n = mesh.nodes.len();
    let node_pec: Vec<Option<u32>> = mesh
        .nodes
        .iter()
        .map(|&p| {
            let mut net = None;
            for s in &model.solids {
                if let Fill::Pec { net: k } = s.fill {
                    if inside(&s.shape, p, tol) {
                        net = Some(k);
                    }
                }
            }
            net
        })
        .collect();
    // Sheets by plane, so each edge tests only its own plane's copper.
    let mut by_plane: HashMap<(usize, i64), Vec<&Sheet>> = HashMap::new();
    let pk = |a: usize, z: f64| (a, (z / (tol * 10.0)).round() as i64);
    for sh in &model.sheets {
        by_plane.entry(pk(sh.axis, sh.at)).or_default().push(sh);
    }
    let mut up: Vec<u32> = (0..n as u32).collect();
    fn find(up: &mut [u32], mut a: u32) -> u32 {
        while up[a as usize] != a {
            up[a as usize] = up[up[a as usize] as usize];
            a = up[a as usize];
        }
        a
    }
    let mut seen: std::collections::HashSet<(u32, u32)> = Default::default();
    for t in &mesh.tets {
        for (i, j) in LOCAL_EDGES {
            let e = ekey(t[i], t[j]);
            if !seen.insert(e) {
                continue;
            }
            let (p, q) = (mesh.nodes[e.0 as usize], mesh.nodes[e.1 as usize]);
            let mut joined = matches!((node_pec[e.0 as usize], node_pec[e.1 as usize]),
                (Some(a), Some(b)) if a == b);
            if !joined {
                let m = scale(add(p, q), 0.5);
                'ax: for a in 0..3 {
                    if (p[a] - q[a]).abs() >= tol {
                        continue;
                    }
                    if let Some(list) = by_plane.get(&pk(a, p[a])) {
                        for sh in list {
                            // As the PEC test: the ends on any sheet of
                            // the net in this plane.
                            let on_net = |x: [f64; 3]| {
                                list.iter().any(|t| t.net == sh.net && on_sheet(t, x, tol))
                            };
                            if on_sheet(sh, m, tol) && on_net(p) && on_net(q) {
                                joined = true;
                                break 'ax;
                            }
                        }
                    }
                }
            }
            if joined {
                let (a, b) = (find(&mut up, e.0), find(&mut up, e.1));
                if a != b {
                    up[a as usize] = b;
                }
            }
        }
    }
    // The conductor components on each driven port's face, by net.
    let face = |p: &Port| {
        if p.high {
            model.hi[p.axis]
        } else {
            model.lo[p.axis]
        }
    };
    let mut ends: Vec<(usize, u32, Vec<u32>)> = Vec::new();
    for (pi, p) in model.ports.iter().enumerate().filter(|(_, p)| !p.passive) {
        let nets: Vec<u32> = match p.mode {
            Mode::Tem { signal } => vec![signal],
            Mode::Diff { plus, minus } => vec![plus, minus],
            Mode::Te10 => vec![],
        };
        let at = face(p);
        for net in nets {
            let mut comps = Vec::new();
            for (i, q) in mesh.nodes.iter().enumerate() {
                if (q[p.axis] - at).abs() < tol
                    && model.conductor_at(*q, tol, 2 * p.axis + p.high as usize) == Some(net)
                {
                    let c = find(&mut up, i as u32);
                    if !comps.contains(&c) {
                        comps.push(c);
                    }
                }
            }
            ends.push((pi, net, comps));
        }
    }
    // Components touching a lumped port's rectangle.
    let mut at_lumped: Vec<u32> = Vec::new();
    for (i, q) in mesh.nodes.iter().enumerate() {
        if model.lumped.iter().any(|l| l.holds(*q, tol)) {
            let c = find(&mut up, i as u32);
            if !at_lumped.contains(&c) {
                at_lumped.push(c);
            }
        }
    }
    // One driven port and no lumped one (an antenna's feed): its copper
    // ends in the radiator by design, with nothing to reach.
    let driven: std::collections::HashSet<usize> = ends.iter().map(|e| e.0).collect();
    if driven.len() < 2 && model.lumped.is_empty() {
        return ends
            .iter()
            .filter(|e| e.2.is_empty())
            .map(|(pi, net, _)| {
                format!(
                    "port {}: no mesh copper of net {net} on the port face",
                    model.ports[*pi].name
                )
            })
            .collect();
    }
    let mut out = Vec::new();
    for (k, (pi, net, comps)) in ends.iter().enumerate() {
        let whole = comps.iter().any(|c| {
            at_lumped.contains(c)
                || ends
                    .iter()
                    .enumerate()
                    .any(|(j, e)| j != k && e.0 != *pi && e.2.contains(c))
        });
        if !whole {
            let name = &model.ports[*pi].name;
            out.push(if comps.is_empty() {
                format!("port {name}: no mesh copper of net {net} on the port face")
            } else {
                format!(
                    "port {name}: net {net}'s copper from the port reaches no other port or pin"
                )
            });
        }
    }
    out
}

/// Debug: the conductors as the mesh sees them (nodes joined by PEC
/// edges), and whether each driven port's signal copper at its face is
/// joined to the others'.
fn conn_report(model: &Model, mesh: &Mesh, pec: &HashMap<Key, bool>, tol: f64) {
    let n = mesh.nodes.len();
    let mut up: Vec<u32> = (0..n as u32).collect();
    fn find(up: &mut [u32], mut a: u32) -> u32 {
        while up[a as usize] != a {
            up[a as usize] = up[up[a as usize] as usize];
            a = up[a as usize];
        }
        a
    }
    for (k, v) in pec {
        if *v && k.0 == 0 {
            let (a, b) = (find(&mut up, k.1[0]), find(&mut up, k.1[1]));
            if a != b {
                up[a as usize] = b;
            }
        }
    }
    for (pi, p) in model.ports.iter().enumerate().filter(|(_, p)| !p.passive) {
        let at = if p.high {
            model.hi[p.axis]
        } else {
            model.lo[p.axis]
        };
        let nets: Vec<u32> = match p.mode {
            Mode::Tem { signal } => vec![signal],
            Mode::Diff { plus, minus } => vec![plus, minus],
            Mode::Te10 => vec![],
        };
        for net in nets {
            let mut comps: Vec<u32> = Vec::new();
            for (i, q) in mesh.nodes.iter().enumerate() {
                if (q[p.axis] - at).abs() < tol
                    && model.conductor_at(*q, tol, 2 * p.axis + p.high as usize) == Some(net)
                {
                    let c = find(&mut up, i as u32);
                    if !comps.contains(&c) {
                        comps.push(c);
                    }
                }
            }
            // How many nodes each component has, and where it reaches.
            for c in &comps {
                let mut cnt = 0;
                let mut lo = [f64::MAX; 3];
                let mut hi = [f64::MIN; 3];
                for i in 0..n {
                    if find(&mut up, i as u32) == *c {
                        cnt += 1;
                        for a in 0..3 {
                            lo[a] = lo[a].min(mesh.nodes[i][a]);
                            hi[a] = hi[a].max(mesh.nodes[i][a]);
                        }
                    }
                }
                eprintln!(
                    "  conn: port {} net {net}: component {c} ({cnt} nodes) spans x {:.1}..{:.1} y {:.1}..{:.1} z {:.1}..{:.1} mil",
                    pi + 1,
                    lo[0] / 25.4e-6,
                    hi[0] / 25.4e-6,
                    lo[1] / 25.4e-6,
                    hi[1] / 25.4e-6,
                    lo[2] / 25.4e-6,
                    hi[2] / 25.4e-6
                );
            }
        }
    }
    // Each plane's copper in the mesh against the model's own area.
    for s in &model.sheets {
        let (u, v) = others(s.axis);
        let area = |p: &[[f64; 2]]| {
            let n = p.len();
            let k = (0..n).map(|i| {
                let (a, b) = (p[i], p[(i + 1) % n]);
                a[0] * b[1] - a[1] * b[0]
            });
            k.sum::<f64>().abs() / 2.0
        };
        let mut done: std::collections::HashSet<[u32; 3]> = Default::default();
        let (mut got, mut far) = (0.0, 0.0);
        for t in &mesh.tets {
            for k in 0..4 {
                let mut f = [t[(k + 1) % 4], t[(k + 2) % 4], t[(k + 3) % 4]];
                f.sort_unstable();
                let q = f.map(|n| mesh.nodes[n as usize]);
                let m = scale(add(add(q[0], q[1]), q[2]), 1.0 / 3.0);
                let flat = q.iter().all(|q| (q[s.axis] - s.at).abs() < tol);
                if !flat || !on_sheet(s, m, tol) || !done.insert(f) {
                    continue;
                }
                let on = |a: u32, b: u32| {
                    let e = ekey(a, b);
                    pec.iter()
                        .any(|(k, v)| *v && k.0 == 0 && ekey(k.1[0], k.1[1]) == e)
                };
                let a = area(&q.map(|q| [q[u], q[v]]));
                if on(f[0], f[1]) && on(f[1], f[2]) && on(f[0], f[2]) {
                    got += a;
                } else {
                    far += a;
                }
            }
        }
        eprintln!(
            "  conn: net {}: copper {:.2} mm2 of {:.2}, {:.2} on it but not copper",
            s.net,
            got * 1e6,
            area(&s.poly) * 1e6,
            far * 1e6
        );
    }
    for s in &model.solids {
        if let Fill::Pec { net } = s.fill {
            let n = (mesh.tets.iter())
                .filter(|t| {
                    t.iter()
                        .all(|n| inside(&s.shape, mesh.nodes[*n as usize], tol))
                })
                .count();
            eprintln!("  conn: solid of net {net}: {n} tetrahedra");
        }
    }
    // Each lumped port's two ends: the conductor component of the nearest
    // PEC node to each; the same component is a short across the port.
    let mut on_pec = vec![false; n];
    for (k, v) in pec {
        if *v && k.0 == 0 {
            on_pec[k.1[0] as usize] = true;
            on_pec[k.1[1] as usize] = true;
        }
    }
    for l in &model.lumped {
        let (u, w) = others(l.axis);
        let ca = l.current_axis();
        let mid = 0.5 * (l.lo[1 - l.dir] + l.hi[1 - l.dir]);
        let mut end = |v: f64| {
            let mut p = [0.0; 3];
            p[l.axis] = l.z;
            p[ca] = v;
            p[if ca == u { w } else { u }] = mid;
            let mut best: Option<(u32, f64)> = None;
            for (i, q) in mesh.nodes.iter().enumerate() {
                let d = sub(*q, p);
                let d = dot(d, d);
                if on_pec[i] && best.is_none_or(|b| d < b.1) {
                    best = Some((i as u32, d));
                }
            }
            best.map(|(i, d)| (find(&mut up, i), d.sqrt() / 1e-3))
        };
        let (a, b) = (end(l.lo[l.dir]), end(l.hi[l.dir]));
        eprintln!(
            "  conn: lumped {}: low end {:?}, high end {:?} (component, mm away){}",
            l.name,
            a,
            b,
            if matches!((a, b), (Some(x), Some(y)) if x.0 == y.0) {
                "  SHORT"
            } else {
                ""
            }
        );
        for c in [a, b].into_iter().flatten().map(|x| x.0) {
            let (mut cnt, mut lo, mut hi) = (0, [f64::MAX; 3], [f64::MIN; 3]);
            for i in 0..n {
                if find(&mut up, i as u32) == c {
                    cnt += 1;
                    for k in 0..3 {
                        lo[k] = lo[k].min(mesh.nodes[i][k]);
                        hi[k] = hi[k].max(mesh.nodes[i][k]);
                    }
                }
            }
            eprintln!(
                "    component {c}: {cnt} nodes, x {:.2}..{:.2} y {:.2}..{:.2} z {:.2}..{:.2} mm",
                lo[0] * 1e3,
                hi[0] * 1e3,
                lo[1] * 1e3,
                hi[1] * 1e3,
                lo[2] * 1e3,
                hi[2] * 1e3
            );
        }
    }
}

/// The 2D potential problem on a port: Lagrange elements of order `p`
/// (1 or 2) on the port triangles each cut `sub_n` x `sub_n`.
struct Port2d {
    c: f64,
    c0: f64,
    /// −∇φ at each parent triangle's quadrature points (sub_n = 1 only),
    /// with the dielectrics and without (the magnetic field's shape).
    e: Vec<[[f64; 3]; 6]>,
    e0: Vec<[[f64; 3]; 6]>,
}

fn port_2d(
    model: &Model,
    mesh: &Mesh,
    pt: &Port,
    tris: &[BFace],
    tri_eps: &[f64],
    tri_pec: &[Option<u32>],
    node_metal: &[Option<u32>],
    signal: (u32, Option<u32>),
    tol: f64,
    sub_n: usize,
    p_order: usize,
) -> Result<Port2d, String> {
    let _ = others(pt.axis);
    let q = 1.0 / (tol * 10.0);
    let mut fidx: HashMap<[i64; 3], usize> = HashMap::new();
    let mut fnodes: Vec<[f64; 3]> = Vec::new();
    let mut node_at = |x: [f64; 3]| -> usize {
        let key = [
            (x[0] * q).round() as i64,
            (x[1] * q).round() as i64,
            (x[2] * q).round() as i64,
        ];
        *fidx.entry(key).or_insert_with(|| {
            fnodes.push(x);
            fnodes.len() - 1
        })
    };
    // Sub-triangles: (corner points, parent).
    let mut ftris: Vec<([[f64; 3]; 3], usize)> = Vec::new();
    for (ti, bf) in tris.iter().enumerate() {
        let p = face_nodes(mesh, &bf.f);
        let pt_at = |i: usize, j: usize| -> [f64; 3] {
            let (a, b) = (i as f64 / sub_n as f64, j as f64 / sub_n as f64);
            add(
                add(scale(p[0], 1.0 - a - b), scale(p[1], a)),
                scale(p[2], b),
            )
        };
        for i in 0..sub_n {
            for j in 0..sub_n - i {
                ftris.push(([pt_at(i, j), pt_at(i + 1, j), pt_at(i, j + 1)], ti));
                if i + j + 1 < sub_n {
                    ftris.push(([pt_at(i + 1, j), pt_at(i + 1, j + 1), pt_at(i, j + 1)], ti));
                }
            }
        }
    }
    // Element nodes: corners, then (P2) side midpoints in TRI_EDGES order.
    let elems: Vec<Vec<usize>> = ftris
        .iter()
        .map(|(c, _)| {
            let mut v: Vec<usize> = c.iter().map(|x| node_at(*x)).collect();
            if p_order == 2 {
                for (a, b) in TRI_EDGES {
                    v.push(node_at(scale(add(c[a], c[b]), 0.5)));
                }
            }
            v
        })
        .collect();
    let nn = fnodes.len();
    let mut fixed: Vec<Option<f64>> = vec![None; nn];
    let vp = if signal.1.is_some() { 0.5 } else { 1.0 };
    let pot = |n: u32| {
        if n == signal.0 {
            vp
        } else if Some(n) == signal.1 {
            -vp
        } else {
            0.0
        }
    };
    let face = 2 * pt.axis + pt.high as usize;
    // Sheets and PEC walls: on the true shapes (they are flat). For the
    // mode's shape (sub_n 1) a side's midpoint is metal only when the whole
    // side is, as an edge is in 3D: a side from a strip across its gap into
    // the pour is not, though its midpoint lies on the pour already. (Taken
    // as metal, a CPWG port with its gap's edge between mesh lines lost 17%
    // of the power, on one mesh and not on the next.)
    let mut spans = vec![false; nn];
    if sub_n == 1 && p_order == 2 {
        let at = |i: usize| model.surface_conductor_at(fnodes[i], tol, face);
        for el in &elems {
            for (k, (a, b)) in TRI_EDGES.iter().enumerate() {
                let m = at(el[3 + k]);
                if m.is_some() && (at(el[*a]) != m || at(el[*b]) != m) {
                    spans[el[3 + k]] = true;
                }
            }
        }
    }
    for (i, p) in fnodes.iter().enumerate() {
        if spans[i] {
            continue;
        }
        if let Some(n) = model.surface_conductor_at(*p, tol, face) {
            fixed[i] = Some(pot(n));
        }
    }
    // A port smaller than its conducting wall: its rim is that wall's
    // metal, as the 3D field has it. (Left free, an edge launch's line port
    // read 17% of the power as not its mode.)
    if model.walls[face].is_conductor() {
        let (u, w) = others(pt.axis);
        for (i, p) in fnodes.iter().enumerate() {
            // (On the box's own side that side's wall says what it is.)
            let on = |a: usize, k: usize| {
                [pt.lo[k], pt.hi[k]].iter().any(|b| {
                    (p[a] - b).abs() < tol
                        && (b - model.lo[a]).abs() > tol
                        && (b - model.hi[a]).abs() > tol
                })
            };
            if fixed[i].is_none() && (on(u, 0) || on(w, 1)) {
                fixed[i] = Some(0.0);
            }
        }
    }
    // Metal solids as the 3D mesh holds them, not as the round shapes: a
    // point of a PEC tetrahedron's face is metal when every corner it
    // leans on is a metal node of that net, the rule the 3D keys follow
    // (`node_pec`). A faceted tube's sides have their midpoints inside the
    // dielectric (true metal there left the 2D mode with field along sides
    // the 3D field cannot have: a coax read |S21|² 0.87-0.91), and a
    // coarse tetrahedron reaching past a thin pin is metal only at its
    // metal corners (taking it whole fattened a 0.3 mm pin to 0.65 mm).
    let (u, w) = others(pt.axis);
    for (k, (_, par)) in ftris.iter().enumerate() {
        let Some(n) = tri_pec[*par] else { continue };
        let f = tris[*par].f;
        let mask: Vec<bool> = f
            .iter()
            .map(|&c| node_metal[c as usize] == Some(n))
            .collect();
        if !mask.iter().any(|&m| m) {
            continue;
        }
        let c = face_nodes(mesh, &f);
        let (x0, y0) = (c[0][u], c[0][w]);
        let (ax, ay) = (c[1][u] - x0, c[1][w] - y0);
        let (bx, by) = (c[2][u] - x0, c[2][w] - y0);
        let det = ax * by - ay * bx;
        if det.abs() < 1e-30 {
            continue;
        }
        for &i in &elems[k] {
            if fixed[i].is_some() {
                continue;
            }
            let (px, py) = (fnodes[i][u] - x0, fnodes[i][w] - y0);
            let l1 = (px * by - py * bx) / det;
            let l2 = (ax * py - ay * px) / det;
            let l = [1.0 - l1 - l2, l1, l2];
            if (0..3).all(|j| mask[j] || l[j].abs() < 1e-6) {
                fixed[i] = Some(pot(n));
            }
        }
    }
    // A pin thinner than the mesh has no metal tetrahedra yet: take the
    // true shapes so the first pass can start (the port refines it).
    if !fixed.contains(&Some(vp)) || (signal.1.is_some() && !fixed.contains(&Some(-vp))) {
        for (i, p) in fnodes.iter().enumerate() {
            if fixed[i].is_none() {
                if let Some(n) = model.conductor_at(*p, tol, face) {
                    fixed[i] = Some(pot(n));
                }
            }
        }
    }
    if std::env::var_os("TRACE_FEM_PORTDBG").is_some() {
        let sig: Vec<[f64; 3]> = (0..nn)
            .filter(|&i| fixed[i] == Some(vp))
            .map(|i| fnodes[i])
            .collect();
        if !sig.is_empty() {
            let c = sig
                .iter()
                .fold([0.0; 3], |a, p| add(a, scale(*p, 1.0 / sig.len() as f64)));
            let d = |p: &[f64; 3]| dot(sub(*p, c), sub(*p, c)).sqrt();
            let rs = sig.iter().map(d).fold(0.0, f64::max);
            let rg = (0..nn)
                .filter(|&i| fixed[i] == Some(0.0))
                .map(|i| d(&fnodes[i]))
                .fold(f64::MAX, f64::min);
            let free_in = (0..nn)
                .filter(|&i| fixed[i].is_none() && d(&fnodes[i]) < rs)
                .count();
            eprintln!(
                "  port {} 2D (sub {sub_n}): {} nodes, signal out to {:.4} mm, ground from {:.4} mm, {} free nodes inside the signal radius",
                pt.name, nn, rs * 1e3, rg * 1e3, free_in
            );
            let mut hist: std::collections::BTreeMap<i64, f64> = Default::default();
            for (cn, par) in ftris.iter() {
                let m = scale(add(add(cn[0], cn[1]), cn[2]), 1.0 / 3.0);
                let r = d(&m);
                if r > rs && r < rg {
                    *hist
                        .entry((tri_eps[*par] * 100.0).round() as i64)
                        .or_default() += tri_geo(*cn).1;
                }
            }
            let _ = &hist;
            if let Ok(path) = std::env::var("TRACE_FEM_PORTCSV") {
                let mut t = String::new();
                for i in 0..nn {
                    let c = match fixed[i] {
                        Some(x) if x == vp => 1,
                        Some(_) => 2,
                        None => 0,
                    };
                    t += &format!(
                        "{},{},{},{c}
",
                        fnodes[i][0], fnodes[i][1], fnodes[i][2]
                    );
                }
                let _ = std::fs::write(format!("{path}_{sub_n}.csv"), t);
            }
            eprintln!(
                "    eps in the gap (er x100: area mm2): {:?}",
                hist.iter()
                    .map(|(k, v)| (*k, (v * 1e6 * 1000.0).round() / 1000.0))
                    .collect::<Vec<_>>()
            );
        }
    }
    if !fixed.contains(&Some(vp)) || (signal.1.is_some() && !fixed.contains(&Some(-vp))) {
        return Err(format!(
            "port {}: the signal conductor does not cross the port",
            pt.name
        ));
    }
    let mut nf = 0;
    let free: Vec<Option<usize>> = fixed
        .iter()
        .map(|f| {
            f.is_none().then(|| {
                nf += 1;
                nf - 1
            })
        })
        .collect();
    // Shape gradients at barycentric point l.
    let grads = |g: &[[f64; 3]; 3], l: &[f64; 3]| -> Vec<[f64; 3]> {
        if p_order == 1 {
            g.to_vec()
        } else {
            let mut v: Vec<[f64; 3]> = (0..3).map(|i| scale(g[i], 4.0 * l[i] - 1.0)).collect();
            for (a, b) in TRI_EDGES {
                v.push(scale(add(scale(g[a], l[b]), scale(g[b], l[a])), 4.0));
            }
            v
        }
    };
    let geo: Vec<(f64, [[f64; 3]; 3])> = ftris
        .iter()
        .map(|(c, _)| {
            let (_, a, g) = tri_geo(*c);
            (a, g)
        })
        .collect();
    let solve = |with_eps: bool| -> (Vec<f64>, f64) {
        let mut kt: Vec<Triplet<usize, usize, f64>> = Vec::new();
        let mut rhs = vec![0.0; nf];
        for (k, el) in elems.iter().enumerate() {
            let (area, g) = geo[k];
            let e = if with_eps { tri_eps[ftris[k].1] } else { 1.0 };
            let nl = el.len();
            let mut m = vec![0.0; nl * nl];
            for (l, wq) in &Q_TRI4 {
                let gr = grads(&g, l);
                for i in 0..nl {
                    for j in 0..nl {
                        m[i * nl + j] += wq * area * e * dot(gr[i], gr[j]);
                    }
                }
            }
            for i in 0..nl {
                let Some(fi) = free[el[i]] else { continue };
                for j in 0..nl {
                    match free[el[j]] {
                        Some(fj) => kt.push(Triplet::new(fi, fj, m[i * nl + j])),
                        None => rhs[fi] -= m[i * nl + j] * fixed[el[j]].unwrap(),
                    }
                }
            }
        }
        let mut phi: Vec<f64> = fixed.iter().map(|f| f.unwrap_or(0.0)).collect();
        if nf > 0 {
            let a = SparseColMat::<usize, f64>::try_new_from_triplets(nf, nf, &kt).unwrap();
            let lu = a.sp_lu().unwrap();
            let mut x = faer::Mat::<f64>::zeros(nf, 1);
            for i in 0..nf {
                x[(i, 0)] = rhs[i];
            }
            let x = lu.solve(&x);
            for (gi, f) in free.iter().enumerate() {
                if let Some(fi) = f {
                    phi[gi] = x[(*fi, 0)];
                }
            }
        }
        let mut c = 0.0;
        for (k, el) in elems.iter().enumerate() {
            let (area, g) = geo[k];
            let e = if with_eps { tri_eps[ftris[k].1] } else { 1.0 };
            for (l, wq) in &Q_TRI4 {
                let gr = grads(&g, l);
                let mut v = [0.0; 3];
                for i in 0..el.len() {
                    v = add(v, scale(gr[i], phi[el[i]]));
                }
                c += wq * area * e * dot(v, v);
            }
        }
        (phi, c)
    };
    let (phi, c) = solve(true);
    let (phi0, c0) = solve(false);
    let mut e = Vec::new();
    let mut e0 = Vec::new();
    if sub_n == 1 {
        for (k, el) in elems.iter().enumerate() {
            // The parent's own vertex order, so the quadrature points line
            // up with the 3D integrals.
            let (_, g) = geo[k];
            let mut v = [[0.0; 3]; 6];
            let mut v0 = [[0.0; 3]; 6];
            for (qi, (l, _)) in Q_TRI4.iter().enumerate() {
                let gr = grads(&g, l);
                for i in 0..el.len() {
                    v[qi] = add(v[qi], scale(gr[i], -phi[el[i]]));
                    v0[qi] = add(v0[qi], scale(gr[i], -phi0[el[i]]));
                }
            }
            e.push(v);
            e0.push(v0);
        }
    }
    Ok(Port2d { c, c0, e, e0 })
}

/// Solve the port's mode on its triangles.
fn port_mode(
    model: &Model,
    mesh: &Mesh,
    pt: &Port,
    tris: &[BFace],
    eps: &[c64],
    tet_pec: &[Option<u32>],
    node_metal: &[Option<u32>],
    k0: f64,
    tol: f64,
    order: usize,
) -> Result<PortMesh, String> {
    let (u, w) = others(pt.axis);
    let tri_eps: Vec<f64> = tris.iter().map(|t| eps[t.tet].re).collect();
    let tri_pec: Vec<Option<u32>> = tris.iter().map(|t| tet_pec[t.tet]).collect();
    // How far the mesh's own port Z0 is from the fine 2D solve's.
    let mut gap = 0.0;
    let (e, e0, info, norm) = match pt.mode {
        Mode::Te10 => {
            let (a, b) = (pt.hi[0] - pt.lo[0], pt.hi[1] - pt.lo[1]);
            // The wide side carries the sine; E points across the narrow side.
            let (wide, along, w0, dir) = if a >= b {
                (a, u, pt.lo[0], w)
            } else {
                (b, w, pt.lo[1], u)
            };
            let er = tri_eps.iter().cloned().fold(0.0, f64::max);
            let kc = std::f64::consts::PI / wide;
            let b2 = k0 * k0 * er - kc * kc;
            if b2 <= 0.0 {
                return Err(format!(
                    "port {}: TE10 is cut off at this frequency",
                    pt.name
                ));
            }
            let beta = b2.sqrt();
            let zte = ETA0 * k0 / beta;
            let mut e = Vec::new();
            for t in tris {
                let p = face_nodes(mesh, &t.f);
                let mut v = [[0.0; 3]; 6];
                for (q, (l, _)) in Q_TRI4.iter().enumerate() {
                    let x = add(add(scale(p[0], l[0]), scale(p[1], l[1])), scale(p[2], l[2]));
                    v[q][dir] = (kc * (x[along] - w0)).sin();
                }
                e.push(v);
            }
            (
                e.clone(),
                e,
                PortInfo {
                    z0: zte,
                    eeff: (beta / k0).powi(2),
                    beta,
                },
                None,
            )
        }
        Mode::Tem { .. } | Mode::Diff { .. } => {
            let signal = match pt.mode {
                Mode::Diff { plus, minus } => (plus, Some(minus)),
                Mode::Tem { signal } => (signal, None),
                Mode::Te10 => unreachable!(),
            };
            // Z0 and Er,eff from a fine second-order solve; the mode's shape
            // on the 3D mesh's own triangles at the 3D order, so the 3D
            // field can match it exactly (a finer shape would leak power).
            let fine = if tris.len() < 2000 {
                6
            } else if tris.len() < 8000 {
                3
            } else {
                2
            };
            let f = port_2d(
                model, mesh, pt, tris, &tri_eps, &tri_pec, node_metal, signal, tol, fine, 2,
            )?;
            let shape = port_2d(
                model,
                mesh,
                pt,
                tris,
                &tri_eps,
                &tri_pec,
                node_metal,
                signal,
                tol,
                1,
                order.min(2),
            )?;
            // Z0 from the fine solve; the gap to the mesh's own triangles
            // tells the solver to refine a coarse port face first.
            let zf = ETA0 / (f.c * f.c0).sqrt();
            let zs = ETA0 / (shape.c * shape.c0).sqrt();
            gap = (zs - zf).abs() / zf;
            let eeff = f.c / f.c0;
            if std::env::var_os("TRACE_FEM_PORTDBG").is_some() {
                let mut hist: Vec<(i64, usize, f64)> = Vec::new();
                for (ti, t) in tris.iter().enumerate() {
                    let k = (tri_eps[ti] * 1000.0).round() as i64;
                    let (_, a, _) = tri_geo(face_nodes(mesh, &t.f));
                    match hist.iter_mut().find(|h| h.0 == k) {
                        Some(h) => {
                            h.1 += 1;
                            h.2 += a;
                        }
                        None => hist.push((k, 1, a)),
                    }
                }
                for h in &mut hist {
                    h.2 *= 1e6;
                }
                eprintln!(
                    "  port {} faces by er (x1000, faces, mm2): {hist:?}",
                    pt.name
                );
                eprintln!(
                    "  port {}: fine Z0 {zf:.2} (eeff {eeff:.3}), on the mesh {zs:.2} (eeff {:.3})",
                    pt.name,
                    shape.c / shape.c0
                );
            }
            let z0 = zf;
            (
                shape.e,
                shape.e0,
                PortInfo {
                    z0,
                    eeff,
                    beta: k0 * eeff.sqrt(),
                },
                Some(z0),
            )
        }
    };
    let mut ee = 0.0;
    let mut ee0 = 0.0;
    for (ti, t) in tris.iter().enumerate() {
        let (_, area, _) = tri_geo(face_nodes(mesh, &t.f));
        for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
            ee += wq * area * dot(e[ti][q], e[ti][q]);
            ee0 += wq * area * dot(e[ti][q], e0[ti][q]);
        }
    }
    // The power of a unit mode from its own shape on the mesh, ½ β ∫e·e0
    // / (k0 η0), the same functional the port drives and reads with: with
    // the fine 2D solve's Z0 in its place S lost reciprocity against
    // lumped ports by the 2D gap (a microstrip into a gap port: S21 0.691
    // vs S12 0.656), so a pin port's S21 read high and the column's power
    // over 1. S is then on the line's own impedance as the mesh holds it
    // (a uniform line matched), and Z0, which renormalises it, stays the
    // fine solve's (TE10: the same as ee / Zte).
    let norm = match norm {
        Some(zf) if ee0 > 0.0 => {
            let zm = k0 * ETA0 / (info.beta * ee0);
            // A coarse port face shows here: refine it first.
            gap = gap.max((zm - zf).abs() / zf);
            (1.0 / zm).sqrt()
        }
        Some(z0) => (1.0 / z0).sqrt(),
        None => (ee / info.z0).sqrt(),
    };
    // 2D error: jumps of the normal flux (mean field) across triangle sides.
    let mut sides: HashMap<(u32, u32), Vec<(usize, f64)>> = HashMap::new();
    for (ti, t) in tris.iter().enumerate() {
        let p = face_nodes(mesh, &t.f);
        let mean = scale(e[ti].iter().fold([0.0; 3], |a, v| add(a, *v)), 1.0 / 6.0);
        let d = scale(mean, tri_eps[ti]);
        for (a, b) in TRI_EDGES {
            let k = ekey(t.f[a], t.f[b]);
            let o = p[3 - a - b];
            let side = sub(mesh.nodes[k.1 as usize], mesh.nodes[k.0 as usize]);
            let len = dot(side, side).sqrt();
            let r = sub(o, mesh.nodes[k.0 as usize]);
            let r = sub(r, scale(side, dot(r, side) / (len * len)));
            // Outward normal of this side, in the plane.
            let m = scale(r, -1.0 / dot(r, r).sqrt());
            sides.entry(k).or_default().push((ti, dot(d, m) * len));
        }
    }
    let mut err = vec![0.0; tris.len()];
    for v in sides.values() {
        if v.len() == 2 {
            let j = (v[0].1 + v[1].1).powi(2);
            err[v[0].0] += j;
            err[v[1].0] += j;
        }
    }
    Ok(PortMesh {
        tris: tris.to_vec(),
        e,
        e0,
        ee0,
        info,
        norm,
        ee,
        err,
        gap,
    })
}

fn czero() -> c64 {
    c64::new(0.0, 0.0)
}

/// The tangential traces of the tetrahedron's basis functions on a
/// boundary face at its quadrature points: for each quadrature point, the
/// (local basis index, tangential value) of the functions living there.
fn face_traces(mesh: &Mesh, asm: &Assembled, bf: &BFace) -> (f64, Vec<Vec<(usize, [f64; 3])>>) {
    let s = &asm.tets[bf.tet];
    let geo = tet_geo(tet_nodes(mesh, s));
    let (n, area, _) = tri_geo(face_nodes(mesh, &bf.f));
    let ks = keys(s, asm.order);
    let live: Vec<usize> = (0..ks.len()).filter(|&i| on_face(&ks[i], &bf.f)).collect();
    let mut out = Vec::with_capacity(6);
    let mut b = Vec::new();
    for (lq, _) in &Q_TRI4 {
        let mut l = [0.0; 4];
        for k in 0..3 {
            l[bf.local[k]] = lq[k];
        }
        basis(&geo.g, &l, asm.order, &mut b);
        out.push(
            live.iter()
                .map(|&i| {
                    let v = b[i].0;
                    (i, sub(v, scale(n, dot(v, n))))
                })
                .collect(),
        );
    }
    (area, out)
}

/// Solve at one frequency; per excitation, the unknowns, and the S matrix.
/// The system at one frequency, before it is solved: the matrix (local
/// port conditions in it), the ports' low-rank parts and the right-hand
/// sides (see solve_at).
struct Built {
    asm: Assembled,
    k0: f64,
    n: usize,
    iter: bool,
    trip: Csr,
    emass: Vec<[f32; 2]>,
    b0: Vec<Vec<f64>>,
    be: Vec<Vec<f64>>,
    dr: Vec<usize>,
    np: usize,
    nl: usize,
    m2: usize,
    #[allow(dead_code)] // for the fast sweep (next)
    lsrc: Vec<Vec<c64>>,
    lvolt: Vec<Vec<f64>>,
    lcoef: Vec<c64>,
    lscale: Vec<c64>,
    cols: faer::Mat<c64>,
}

fn build_at(
    model: &Model,
    mesh: &Mesh,
    f_ghz: f64,
    order: usize,
    iterative: Option<bool>,
) -> Result<Built, String> {
    let tm = std::time::Instant::now();
    let tlog = |what: &str| {
        if std::env::var_os("TRACE_FEM_TIME").is_some() {
            eprintln!(
                "  t {what}: {:.1} s, {} MB",
                tm.elapsed().as_secs_f64(),
                rss_mb()
            );
        }
    };
    let model = &*model.at_freq(f_ghz);
    let asm = assemble_mesh(model, mesh, f_ghz, order)?;
    tlog("assemble_mesh");
    let k0 = 2.0 * std::f64::consts::PI * f_ghz * 1e9 / C0;
    let n = asm.n;
    if n == 0 {
        return Err("no unknowns".into());
    }
    let quad: Vec<([f64; 4], f64)> = if order >= 2 {
        q_tet4()
    } else {
        Q_TET2.to_vec()
    };
    let nb = if order >= 2 { 20 } else { 6 };
    // Straight into the matrix's own pattern (every pair of unknowns that
    // share a tetrahedron), not a list of entries: a fifth of the memory.
    let mut trip = Csr::pattern(n, &asm.dof);
    tlog("pattern");
    let pmg = order >= 2
        && match std::env::var("TRACE_FEM_PRE").as_deref() {
            Ok("full") => false,
            Ok("pmg") => true,
            _ => {
                let each = FULL_BYTES[asm.pml.contains(&true) as usize];
                let tight = free_memory().is_some_and(|b| (b as f64) < n as f64 * each);
                (n > FULL_MAX || tight) && !light(&trip)
            }
        };
    // TRACE_FEM_DIRECT=1 (debug): the direct solver at any size.
    let direct = std::env::var_os("TRACE_FEM_DIRECT").is_some();
    let iter = !direct && iterative.unwrap_or(n > if pmg { PMG_MIN } else { ITER_MIN });
    // The iterative solver's factor is taken at f_pre: keep ε·mass, on
    // the same pattern.
    // p-multigrid factors at the frequency itself: no ε·mass kept.
    let mut emass: Vec<[f32; 2]> = if iter && !pmg {
        vec![[0.0; 2]; trip.val.len()]
    } else {
        Vec::new()
    };
    let mut b = Vec::new();
    let mut stiff = vec![czero(); nb * nb];
    let mut mass = vec![czero(); nb * nb];
    for (ti, s) in asm.tets.iter().enumerate() {
        let p = tet_nodes(mesh, s);
        let geo = tet_geo(p);
        stiff.iter_mut().for_each(|v| *v = czero());
        mass.iter_mut().for_each(|v| *v = czero());
        for (l, wq) in &quad {
            basis(&geo.g, l, order, &mut b);
            let w = wq * geo.vol;
            if asm.pml[ti] {
                // Uniaxial PML: curl term over Λ, mass term times Λ, with
                // Λ = diag(sy sz / sx, sx sz / sy, sx sy / sz).
                let x: [f64; 3] = std::array::from_fn(|i| (0..4).map(|j| l[j] * p[j][i]).sum());
                let st = model.pml_stretch(x, k0);
                let lam = [
                    st[1] * st[2] / st[0],
                    st[0] * st[2] / st[1],
                    st[0] * st[1] / st[2],
                ];
                let inv = lam.map(|v| v.inv());
                for a in 0..nb {
                    for c in 0..nb {
                        let (ea, ca) = b[a];
                        let (ec, cc) = b[c];
                        let (mut sv, mut mv) = (czero(), czero());
                        for i in 0..3 {
                            sv += inv[i] * (ca[i] * cc[i]);
                            mv += lam[i] * (ea[i] * ec[i]);
                        }
                        stiff[a * nb + c] += sv * w;
                        mass[a * nb + c] += mv * w;
                    }
                }
            } else {
                for a in 0..nb {
                    for c in 0..nb {
                        stiff[a * nb + c].re += w * dot(b[a].1, b[c].1);
                        mass[a * nb + c].re += w * dot(b[a].0, b[c].0);
                    }
                }
            }
        }
        let ke = asm.eps[ti] * (k0 * k0);
        let d = &asm.dof[ti];
        for a in 0..nb {
            let Some(da) = d[a] else { continue };
            for c in 0..nb {
                let Some(dc) = d[c] else { continue };
                let v = stiff[a * nb + c] - ke * mass[a * nb + c];
                let k = trip.at(da, dc);
                trip.val[k] += v;
                if !emass.is_empty() {
                    let em = asm.eps[ti] * mass[a * nb + c];
                    emass[k][0] += em.re as f32;
                    emass[k][1] += em.im as f32;
                }
            }
        }
    }
    let add_face = |trip: &mut Csr, bf: &BFace, coef: c64| {
        let (area, tr) = face_traces(mesh, &asm, bf);
        let d = &asm.dof[bf.tet];
        for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
            for (ia, va) in &tr[q] {
                let Some(da) = d[*ia] else { continue };
                for (ic, vc) in &tr[q] {
                    let Some(dc) = d[*ic] else { continue };
                    trip.add(da, dc, coef * (wq * area * dot(*va, *vc)));
                }
            }
        }
    };
    for (bf, k) in &asm.rad {
        add_face(&mut trip, bf, c64::new(0.0, *k));
    }
    // Ports. Each absorbs everything locally (jβ on its face, which is
    // exact for the mode in a uniform fill) and, as a rank-2 correction
    // solved by Woodbury's identity, swaps that for the exact modal
    // condition on the mode itself: n x curl E = -2jβ e0 + jβ V e0 with
    // V = ∫E·e0 / ∫e·e0, e0 the magnetic shape. On microstrip, where the
    // dielectric makes the electric and magnetic shapes differ, the plain
    // local condition loses a few percent of the power.
    // The driven ports (`asm.ports` holds only these; the passive ones
    // absorb as radiation faces), by their model index.
    let dr: Vec<usize> = (0..model.ports.len())
        .filter(|&i| !model.ports[i].passive)
        .collect();
    let np = dr.len();
    let mut be = vec![vec![0.0f64; n]; np];
    let mut b0 = vec![vec![0.0f64; n]; np];
    for (pi, pm) in asm.ports.iter().enumerate() {
        let jb = c64::new(0.0, pm.info.beta);
        for (ti, bf) in pm.tris.iter().enumerate() {
            add_face(&mut trip, bf, jb);
            let (area, tr) = face_traces(mesh, &asm, bf);
            let d = &asm.dof[bf.tet];
            for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
                for (ia, va) in &tr[q] {
                    if let Some(da) = d[*ia] {
                        be[pi][da as usize] += wq * area * dot(*va, pm.e[ti][q]);
                        b0[pi][da as usize] += wq * area * dot(*va, pm.e0[ti][q]);
                    }
                }
            }
        }
    }
    // Lumped ports: mostly a resistor R carrying an even current across the
    // port's width (as HFSS's lumped ports), its source the current
    // I0 = 1, and the functional that reads its voltage. It enters as a
    // rank-1 term j k0 η0 / (R w²) (u·E)(u·W), u = ∫ W_dir over the
    // rectangle, beside the wave ports' rank-2 ones: the power it takes is
    // then |V|² / 2R, as S reads it. (A local resistive sheet took more
    // where the field across it is uneven, by a pad's edge: on the
    // DAC39RF12 EVM pin port at 535k unknowns 94.5% against S's 88.2%.)
    // LUMPED_SHEET of it can stay a local sheet (that share of the old
    // error comes back with it); none by default.
    let nl = model.lumped.len();
    let mut lsrc = vec![vec![czero(); n]; nl];
    let mut lvolt = vec![vec![0.0f64; n]; nl];
    let mut lcoef = vec![czero(); nl];
    let mut lscale = vec![czero(); nl];
    for (li, lp) in model.lumped.iter().enumerate() {
        let faces = lumped_faces(mesh, &asm, lp, model.tol());
        if faces.is_empty() {
            return Err(format!("lumped port {} has no mesh faces", lp.name));
        }
        let o = 1 - lp.dir;
        let wid = lp.hi[o] - lp.lo[o];
        let len = lp.hi[lp.dir] - lp.lo[lp.dir];
        lcoef[li] = c64::new(0.0, (1.0 - lp.sheet()) * k0 * ETA0 / (lp.r * wid * wid));
        // The local share, as a resistive sheet of R / LUMPED_SHEET.
        let sheet = c64::new(0.0, lp.sheet() * k0 * ETA0 * len / (lp.r * wid));
        // A0⁻¹ u from A0⁻¹ lsrc.
        lscale[li] = c64::new(0.0, wid / (k0 * ETA0));
        // The film's own sheet, across the current: R wid / len.
        let film = if lp.film {
            k0 * ETA0 * len / (lp.r * wid)
        } else {
            0.0
        };
        let film = c64::new(0.0, film);
        let ca = lp.current_axis();
        let cross = 3 - lp.axis - ca;
        if std::env::var_os("TRACE_FEM_PORTDBG").is_some() {
            let free: std::collections::HashSet<u32> = faces
                .iter()
                .flat_map(|bf| asm.dof[bf.tet].iter().flatten().copied())
                .collect();
            eprintln!(
                "  lumped {}: {} faces, {} unknowns on their tetrahedra",
                lp.name,
                faces.len(),
                free.len()
            );
        }
        for bf in &faces {
            let (area, tr) = face_traces(mesh, &asm, bf);
            let d = &asm.dof[bf.tet];
            for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
                for (ia, va) in &tr[q] {
                    let Some(da) = d[*ia] else { continue };
                    let wa = va[ca] * wq * area;
                    lsrc[li][da as usize] += c64::new(0.0, -k0 * ETA0 / wid) * wa;
                    lvolt[li][da as usize] -= wa / wid;
                    for (ic, vc) in &tr[q] {
                        let Some(dc) = d[*ic] else { continue };
                        trip.add(da, dc, sheet * (wa * vc[ca]));
                        trip.add(da, dc, film * (va[cross] * wq * area * vc[cross]));
                    }
                }
            }
        }
    }
    // Columns: [b0 of each port, be of each port, each lumped source].
    let m2 = 2 * np;
    let mut cols = faer::Mat::<c64>::zeros(n, m2 + nl);
    for p in 0..np {
        for r in 0..n {
            cols[(r, p)] = c64::new(b0[p][r], 0.0);
            cols[(r, np + p)] = c64::new(be[p][r], 0.0);
        }
    }
    for l in 0..nl {
        for r in 0..n {
            cols[(r, m2 + l)] = lsrc[l][r];
        }
    }
    Ok(Built {
        asm,
        k0,
        n,
        iter,
        trip,
        emass,
        b0,
        be,
        dr,
        np,
        nl,
        m2,
        lsrc,
        lvolt,
        lcoef,
        lscale,
        cols,
    })
}

fn solve_at(
    model: &Model,
    mesh: &Mesh,
    f_ghz: f64,
    order: usize,
    iterative: Option<bool>,
    pre: Option<(f64, &mut Kept)>,
) -> Result<(Assembled, Vec<Vec<c64>>, Vec<c64>), String> {
    let tm = std::time::Instant::now();
    let tlog = |what: &str| {
        if std::env::var_os("TRACE_FEM_TIME").is_some() {
            eprintln!(
                "  t {what}: {:.1} s, {} MB",
                tm.elapsed().as_secs_f64(),
                rss_mb()
            );
        }
    };
    let Built {
        asm,
        k0,
        n,
        iter,
        trip,
        emass,
        b0,
        be,
        dr,
        np,
        nl,
        m2,
        lvolt,
        lcoef,
        lscale,
        cols,
        ..
    } = build_at(model, mesh, f_ghz, order, iterative)?;
    tlog("matrix");
    let (fp, cache, mut past) = match pre {
        Some((fp, c)) => (fp, Some(&mut c.factor), Some(&mut c.past)),
        None => (f_ghz, None, None),
    };
    // What the fields solved so far make of this frequency: the answer
    // itself, or the place to start from.
    // (With a direct solve only an answer counts, and with many ports the
    // basis has no room for the few frequencies one takes.)
    let guess = iter || Past::BYTES / (16 * n.max(1)) >= 4 * cols.ncols();
    let (first, near) = match &past {
        Some(p) if guess => p.predict(&trip, &cols),
        _ => (Vec::new(), false),
    };
    tlog("prediction");
    let y = if near {
        first
    } else if iter {
        let kp = 2.0 * std::f64::consts::PI * fp * 1e9 / C0;
        let shift = c64::new(k0 * k0 - kp * kp, 0.0);
        // As `build_at` chose: only the full factor needs ε·mass.
        let full = !emass.is_empty();
        if asm.order >= 2 && !full {
            // First-order unknowns: each tetrahedron's six Whitney functions.
            let mut is_w = vec![false; n];
            // In a PML every unknown goes in the factored block: the
            // stretched, lossy terms there stalled the Gauss-Seidel sweeps
            // (GMRES stuck at residual 1).
            let pml_w = std::env::var("TRACE_FEM_PMLW").as_deref() != Ok("0");
            for (ti, d) in asm.dof.iter().enumerate() {
                let all = pml_w && asm.pml[ti];
                for e in d[..if all { d.len() } else { 6 }].iter().flatten() {
                    is_w[*e as usize] = true;
                }
            }
            let grads: Vec<Vec<(u32, f64)>> = node_gradients(&asm)
                .into_iter()
                .filter(|c| c.iter().all(|&(e, _)| is_w[e as usize]))
                .collect();
            // Its factor is small: made at this very frequency (a factor
            // from the anchor frequency took 415 GMRES iterations at 3 GHz
            // against 258 at 2.45 for patch245).
            pmg_solve(
                n,
                trip,
                &cols,
                &grads,
                &is_w,
                &emass,
                c64::new(0.0, 0.0),
                f_ghz,
                cache,
                first,
            )?
        } else {
            iter_solve(
                n,
                trip,
                &cols,
                &node_gradients(&asm),
                &emass,
                shift,
                fp,
                cache,
                first,
            )?
        }
    } else {
        sym_solve(n, trip, &cols, &node_gradients(&asm))?
    };
    if let (Some(p), false) = (past.as_mut(), near || !guess) {
        p.add(&y);
    }
    tlog("solve");
    // A = A0 + U C Uᵀ, U = [b0 | be | u], C = diag(jβ/ee0, -jβ/ee, c_l).
    let m3 = m2 + nl;
    let mut cinv_d = vec![czero(); m3];
    for (p, pm) in asm.ports.iter().enumerate() {
        let jb = c64::new(0.0, pm.info.beta);
        cinv_d[p] = c64::new(pm.ee0, 0.0) / jb;
        cinv_d[np + p] = -c64::new(pm.ee, 0.0) / jb;
    }
    for l in 0..nl {
        cinv_d[m2 + l] = c64::new(1.0, 0.0) / lcoef[l];
    }
    let ulum: Vec<Vec<f64>> = (0..nl)
        .map(|l| {
            let o = 1 - model.lumped[l].dir;
            let wid = model.lumped[l].hi[o] - model.lumped[l].lo[o];
            lvolt[l].iter().map(|v| -v * wid).collect()
        })
        .collect();
    let ylum: Vec<Vec<c64>> = (0..nl)
        .map(|l| y[m2 + l].iter().map(|v| v * lscale[l]).collect())
        .collect();
    let ucol = |k: usize| -> &Vec<f64> {
        if k < np {
            &b0[k]
        } else if k < m2 {
            &be[k - np]
        } else {
            &ulum[k - m2]
        }
    };
    let ycol = |k: usize| -> &Vec<c64> {
        if k < m2 {
            &y[k]
        } else {
            &ylum[k - m2]
        }
    };
    // S = C⁻¹ + Uᵀ A0⁻¹ U.
    // (A port's u is nearly all zeros: only where it is not. 54 ports
    // spent as long here as in the solve.)
    let at = |u: &[f64]| -> Vec<(usize, f64)> {
        let some = u.iter().enumerate().filter(|(_, v)| **v != 0.0);
        some.map(|(r, v)| (r, *v)).collect()
    };
    let us: Vec<Vec<(usize, f64)>> = (0..m3).map(|i| at(ucol(i))).collect();
    let over = |u: &[(usize, f64)], x: &[c64]| -> c64 { u.iter().map(|&(r, v)| x[r] * v).sum() };
    let mut sm = vec![czero(); m3 * m3];
    for i in 0..m3 {
        for j in 0..m3 {
            sm[i * m3 + j] = over(&us[i], ycol(j));
        }
        sm[i * m3 + i] += cinv_d[i];
    }
    let sinv = cinv(&sm, m3);
    // Excitation p: r = 2jβ b0_p, so A0⁻¹ r = 2jβ y[p]; x = z − Y S⁻¹ Uᵀ z.
    let sol = |p: usize| -> Vec<c64> {
        let z: Vec<c64> = if p < np {
            let k2 = c64::new(0.0, 2.0 * asm.ports[p].info.beta);
            y[p].iter().map(|v| *v * k2).collect()
        } else {
            y[m2 + p - np].clone()
        };
        let utz: Vec<c64> = us.iter().map(|u| over(u, &z)).collect();
        let mut coef = vec![czero(); m3];
        for i in 0..m3 {
            for j in 0..m3 {
                coef[i] += sinv[i * m3 + j] * utz[j];
            }
        }
        let mut x = z;
        for j in 0..m3 {
            if coef[j] != czero() {
                let yj = ycol(j);
                for r in 0..n {
                    x[r] -= yj[r] * coef[j];
                }
            }
        }
        x
    };
    let sols: Vec<Vec<c64>> = (0..np + nl).into_par_iter().map(sol).collect();
    // S over the wave ports then the lumped ones, as power waves (peak
    // phasors, power ½|a|²): a wave port's incident amplitude is norm for
    // a unit mode, a lumped port's √R I0 / 2 (I0 = 1), its outgoing
    // (2V - R I0)/(2√R).
    let nt = np + nl;
    let a_in = |pe: usize| -> f64 {
        if pe < np {
            asm.ports[pe].norm
        } else {
            model.lumped[pe - np].r.sqrt() / 2.0
        }
    };
    let mut s = vec![czero(); nt * nt];
    let bs: Vec<Vec<(usize, f64)>> = b0.iter().map(|b| at(b)).collect();
    let vs: Vec<Vec<(usize, f64)>> = lvolt.iter().map(|v| at(v)).collect();
    for pe in 0..nt {
        for (pq, pm) in asm.ports.iter().enumerate() {
            let port = dr[pq];
            let mut v = over(&bs[pq], &sols[pe]) / pm.ee0;
            if pq == pe {
                v -= c64::new(1.0, 0.0);
            }
            let mut v = v * (pm.norm / a_in(pe));
            // De-embed: move both reference planes inwards.
            let mut shift = model.ports[port].deembed * pm.info.beta;
            if pe < np {
                shift += model.ports[dr[pe]].deembed * asm.ports[pe].info.beta;
            }
            v *= c64::new(shift.cos(), shift.sin());
            s[pq * nt + pe] = v;
        }
        for (k, lp) in model.lumped.iter().enumerate() {
            let vk = over(&vs[k], &sols[pe]);
            let src = if pe == np + k { lp.r } else { 0.0 };
            let mut b = (vk * 2.0 - src) / (2.0 * lp.r.sqrt());
            if pe < np {
                let shift = model.ports[dr[pe]].deembed * asm.ports[pe].info.beta;
                b *= c64::new(shift.cos(), shift.sin());
            }
            s[(np + k) * nt + pe] = b / a_in(pe);
        }
    }
    if std::env::var_os("TRACE_FEM_POWER").is_some() {
        power_report(model, mesh, &asm, &sols, &s, nt, k0, &|pe| a_in(pe));
    }
    let np = nt;
    // Copper: each excitation's surface loss comes off the waves that go
    // out of the ports, each by its share. (Off what gets through alone, a
    // filter's S21 fell to nothing out of its band, where nearly all of the
    // wave turns back and loses its share on the way.) A single port's
    // reflection stays: an antenna's loss is off what it radiates.
    if model.copper.is_some() && np > 1 {
        let loss = copper_loss(model, mesh, &asm, &sols, f_ghz);
        for (pe, l) in loss.iter().enumerate() {
            let p_in = 0.5 * a_in(pe) * a_in(pe);
            let eta = l / p_in.max(1e-300);
            let out: f64 = (0..np).map(|q| s[q * np + pe].norm_sqr()).sum();
            if out > 1e-12 {
                let k = ((out - eta).max(0.0) / out).sqrt();
                for q in 0..np {
                    s[q * np + pe] *= k;
                }
            }
        }
    }
    Ok((asm, sols, s))
}

/// Debug (TRACE_FEM_POWER): where each excitation's power goes. Each
/// absorbing face takes ½ √εr ∫|Eₜ|² / η0 (k ∫|Eₜ|² / (2 k0 η0)), the
/// dielectric ½ k0 ε'' ∫|E|² / η0; both as shares of the incident power,
/// beside Σ|S|² over the ports, so the rest is what the model cannot
/// account for.
#[allow(clippy::too_many_arguments)]
fn power_report(
    model: &Model,
    mesh: &Mesh,
    asm: &Assembled,
    sols: &[Vec<c64>],
    s: &[c64],
    nt: usize,
    k0: f64,
    a_in: &dyn Fn(usize) -> f64,
) {
    let tol = model.tol();
    let wall_name = ["x-", "x+", "y-", "y+", "z-", "z+"];
    // Each radiation face's group: a passive port's name, else its wall.
    let group = |bf: &BFace| -> String {
        let p = face_nodes(mesh, &bf.f);
        let c = scale(add(add(p[0], p[1]), p[2]), 1.0 / 3.0);
        for a in 0..3 {
            for (side, b) in [(0, model.lo[a]), (1, model.hi[a])] {
                if !p.iter().all(|q| (q[a] - b).abs() < tol) {
                    continue;
                }
                let (u, w) = others(a);
                if let Some(pt) = model.ports.iter().find(|pt| {
                    pt.axis == a
                        && pt.high == (side == 1)
                        && c[u] > pt.lo[0]
                        && c[u] < pt.hi[0]
                        && c[w] > pt.lo[1]
                        && c[w] < pt.hi[1]
                }) {
                    return format!("term {}", pt.name);
                }
                // Which layer gap the face sits in (by z), for walls.
                return format!("wall {} z={:.0}um", wall_name[2 * a + side], {
                    let zc = c[2] * 1e6;
                    (zc / 50.0).round() * 50.0
                });
            }
        }
        "inside".into()
    };
    let groups: Vec<String> = asm.rad.iter().map(|(bf, _)| group(bf)).collect();
    let quad: Vec<([f64; 4], f64)> = if asm.order >= 2 {
        q_tet4()
    } else {
        Q_TET2.to_vec()
    };
    let drive = model.ports.iter().filter(|p| !p.passive).count();
    for pe in 0..nt.min(drive.max(1)) {
        let x = &sols[pe];
        let p_inc = 0.5 * a_in(pe) * a_in(pe);
        let scale_p = 1.0 / (2.0 * k0 * ETA0) / p_inc;
        let mut by: BTreeMap<String, f64> = BTreeMap::new();
        let (mut walls, mut terms) = (0.0, 0.0);
        for ((bf, k), g) in asm.rad.iter().zip(&groups) {
            let (area, tr) = face_traces(mesh, asm, bf);
            let d = &asm.dof[bf.tet];
            let mut acc = 0.0;
            for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
                let mut e = [czero(); 3];
                for (ia, va) in &tr[q] {
                    if let Some(da) = d[*ia] {
                        for c in 0..3 {
                            e[c] += x[da as usize] * va[c];
                        }
                    }
                }
                acc += wq * area * e.iter().map(|v| v.norm_sqr()).sum::<f64>();
            }
            let p = k * acc * scale_p;
            if g.starts_with("term") {
                terms += p;
            } else {
                walls += p;
            }
            *by.entry(g.clone()).or_insert(0.0) += p;
        }
        // Dielectric loss.
        let mut diel = 0.0;
        let mut b = Vec::new();
        for (ti, st) in asm.tets.iter().enumerate() {
            let epp = -asm.eps[ti].im;
            if epp <= 0.0 {
                continue;
            }
            let geo = tet_geo(tet_nodes(mesh, st));
            let d = &asm.dof[ti];
            for (l, wq) in &quad {
                basis(&geo.g, l, asm.order, &mut b);
                let mut e = [czero(); 3];
                for (ia, bv) in b.iter().enumerate() {
                    if let Some(da) = d[ia] {
                        for c in 0..3 {
                            e[c] += x[da as usize] * bv.0[c];
                        }
                    }
                }
                diel += wq * geo.vol * epp * e.iter().map(|v| v.norm_sqr()).sum::<f64>();
            }
        }
        let diel = diel * k0 * k0 * scale_p;
        // Lumped ports: what each resistor takes (k0 η0 / (R w²) |u·E|²),
        // against what its S says (½|b|² for a port not driven).
        for (li, lp) in model.lumped.iter().enumerate() {
            let o = 1 - lp.dir;
            let wid = lp.hi[o] - lp.lo[o];
            let mut ue = czero();
            for bf in lumped_faces(mesh, asm, lp, tol) {
                let (area, tr) = face_traces(mesh, asm, &bf);
                let d = &asm.dof[bf.tet];
                for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
                    for (ia, va) in &tr[q] {
                        if let Some(da) = d[*ia] {
                            ue += x[da as usize] * (va[lp.current_axis()] * wq * area);
                        }
                    }
                }
            }
            let len = lp.hi[lp.dir] - lp.lo[lp.dir];
            let mut sh = 0.0;
            for bf in lumped_faces(mesh, asm, lp, tol) {
                let (area, tr) = face_traces(mesh, asm, &bf);
                let d = &asm.dof[bf.tet];
                for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
                    let mut e = czero();
                    for (ia, va) in &tr[q] {
                        if let Some(da) = d[*ia] {
                            e += x[da as usize] * va[lp.current_axis()];
                        }
                    }
                    sh += wq * area * e.norm_sqr();
                }
            }
            let p = ((1.0 - lp.sheet()) * ue.norm_sqr() / (wid * wid)
                + lp.sheet() * sh * len / wid)
                * k0
                * ETA0
                / lp.r
                * scale_p;
            let k = drive + li;
            eprintln!(
                "    lumped {} takes {:.4}, its |S|² {:.4}",
                lp.name,
                p,
                if k < nt {
                    s[k * nt + pe].norm_sqr()
                } else {
                    f64::NAN
                }
            );
        }
        // Driven ports' faces: what is not the port's own mode (the even
        // mode of a pair, higher modes) is absorbed by the local jβ there.
        for (pi, pm) in asm.ports.iter().enumerate() {
            let mut et: Vec<[[c64; 3]; 6]> = Vec::with_capacity(pm.tris.len());
            let mut proj = czero();
            for (ti, bf) in pm.tris.iter().enumerate() {
                let (area, tr) = face_traces(mesh, asm, bf);
                let d = &asm.dof[bf.tet];
                let mut v = [[czero(); 3]; 6];
                for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
                    for (ia, va) in &tr[q] {
                        if let Some(da) = d[*ia] {
                            for c in 0..3 {
                                v[q][c] += x[da as usize] * va[c];
                            }
                        }
                    }
                    for c in 0..3 {
                        proj += v[q][c] * (wq * area * pm.e0[ti][q][c]);
                    }
                }
                et.push(v);
            }
            let vm = proj / pm.ee0;
            let mut res = 0.0;
            for (ti, bf) in pm.tris.iter().enumerate() {
                let (_, area, _) = tri_geo(face_nodes(mesh, &bf.f));
                for (q, (_, wq)) in Q_TRI4.iter().enumerate() {
                    let r: f64 = (0..3)
                        .map(|c| (et[ti][q][c] - vm * pm.e[ti][q][c]).norm_sqr())
                        .sum();
                    res += wq * area * r;
                }
            }
            let p = pm.info.beta * res * scale_p;
            *by.entry(format!("port {} not its mode", pi + 1))
                .or_insert(0.0) += p;
            terms += p;
        }
        let ss: f64 = (0..nt).map(|q| s[q * nt + pe].norm_sqr()).sum();
        eprintln!(
            "  power, port {} driven: S {:.3}, walls {:.3}, terminations {:.3}, dielectric {:.3}, \
             sum {:.3}",
            pe + 1,
            ss,
            walls,
            terms,
            diel,
            ss + walls + terms + diel
        );
        let mut v: Vec<(&String, &f64)> = by.iter().collect();
        v.sort_by(|a, b| b.1.total_cmp(a.1));
        for (g, p) in v.iter().take(12) {
            if **p > 1e-3 {
                eprintln!("    {g}: {p:.4}");
            }
        }
        let row: Vec<String> = (0..nt)
            .map(|q| format!("{:.3}", s[q * nt + pe].norm_sqr()))
            .collect();
        eprintln!("    |S|² by port: {}", row.join(" "));
    }
}

/// The mesh faces on a lumped port's rectangle (each once).
fn lumped_faces(mesh: &Mesh, asm: &Assembled, lp: &Lumped, tol: f64) -> Vec<BFace> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let inside = |p: &[f64; 3]| lp.holds(*p, tol);
    for (ti, t) in asm.tets.iter().enumerate() {
        for (a, b, c) in LOCAL_FACES {
            let f = [t[a], t[b], t[c]];
            if f.iter().all(|&v| inside(&mesh.nodes[v as usize])) && seen.insert(f) {
                out.push(BFace {
                    f,
                    tet: ti,
                    local: [a, b, c],
                });
            }
        }
    }
    out
}

/// Per excitation, the power (W, for a unit mode) the conductors'
/// surface resistance dissipates: ½ Rs ∫ |n × H|² over every face of the
/// field region that lies on copper, both sides of a sheet.
fn copper_loss(
    model: &Model,
    mesh: &Mesh,
    asm: &Assembled,
    sols: &[Vec<c64>],
    f_ghz: f64,
) -> Vec<f64> {
    let Some(cu) = model.copper else {
        return vec![0.0; sols.len()];
    };
    const MU0: f64 = 4.0e-7 * std::f64::consts::PI;
    let f = f_ghz * 1e9;
    let w = 2.0 * std::f64::consts::PI * f;
    let rs = (w * MU0 / cu.sigma / 2.0).sqrt() * crate::sim::loss::rough(f, cu.rough_um);
    let edge_ix = |i: usize, j: usize| LOCAL_EDGES.iter().position(|&e| e == (i, j)).unwrap();
    let mut out = vec![0.0; sols.len()];
    let mut b = Vec::new();
    for (ti, (t, d)) in asm.tets.iter().zip(&asm.dof).enumerate() {
        // Inside a conductor: no field.
        if d[..6].iter().all(|x| x.is_none()) {
            continue;
        }
        let pts = tet_nodes(mesh, t);
        let mut geo = None;
        for (a, bb, c) in LOCAL_FACES {
            if d[edge_ix(a, bb)].is_some()
                || d[edge_ix(a, c)].is_some()
                || d[edge_ix(bb, c)].is_some()
            {
                continue;
            }
            let fp = [pts[a], pts[bb], pts[c]];
            // On a box wall: only a wall that is a real plane counts.
            let wall = (0..3).find_map(|ax| {
                for (hi, v) in [(false, model.lo[ax]), (true, model.hi[ax])] {
                    if fp.iter().all(|p| (p[ax] - v).abs() < 1e-12) {
                        return Some(2 * ax + hi as usize);
                    }
                }
                None
            });
            if wall.is_some_and(|k| !cu.walls[k]) {
                continue;
            }
            let (n, area, _) = tri_geo(fp);
            let g = geo.get_or_insert_with(|| tet_geo(pts));
            for (lq, wq) in &Q_TRI4 {
                let mut l = [0.0; 4];
                l[a] = lq[0];
                l[bb] = lq[1];
                l[c] = lq[2];
                for (p, sol) in sols.iter().enumerate() {
                    let (_, curl) = field_at(asm, g, ti, sol, &l, &mut b);
                    // |H| = |∇×E| / (ωμ0); tangential part.
                    let hn = curl[0] * n[0] + curl[1] * n[1] + curl[2] * n[2];
                    let h2 = curl.iter().map(|z| z.norm_sqr()).sum::<f64>() - hn.norm_sqr();
                    out[p] += 0.5 * rs * h2.max(0.0) / (w * MU0).powi(2) * wq * area;
                }
            }
        }
    }
    out
}

/// `Slopes::at` for one frequency. A matrix entry is an integral over the
/// element of fields that go with its shape: with G the gradient of the
/// nodes' motion, curl·curl changes by c(G + Gᵀ - tr G)c and E·E by
/// e(tr G - G - Gᵀ)e. The ports must move as they are.
fn node_slopes(
    model: &Model,
    mesh: &Mesh,
    asm: &Assembled,
    sols: &[Vec<c64>],
    f_ghz: f64,
) -> Option<Vec<Vec<[c64; 3]>>> {
    if !asm.ports.is_empty() || model.lumped.is_empty() || asm.pml.contains(&true) {
        return None;
    }
    let k0 = 2.0 * std::f64::consts::PI * f_ghz * 1e9 / C0;
    let np = sols.len();
    let pairs: Vec<(usize, usize)> = (0..np).flat_map(|p| (0..=p).map(move |q| (q, p))).collect();
    let quad: Vec<([f64; 4], f64)> = if asm.order >= 2 {
        q_tet4()
    } else {
        Q_TET2.to_vec()
    };
    type V = [c64; 3];
    let zero = || vec![vec![[czero(); 3]; mesh.nodes.len()]; pairs.len()];
    let dotc = |a: &V, b: &V| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    // Onto the nodes: V's gradient is the sum of node motions by the
    // barycentrics' gradients.
    let give = |out: &mut Vec<V>, s: &[u32; 4], g: &[[f64; 3]; 4], t: &[V; 3]| {
        for (n, g) in s.iter().zip(g) {
            for i in 0..3 {
                out[*n as usize][i] += t[i][0] * g[0] + t[i][1] * g[1] + t[i][2] * g[2];
            }
        }
    };
    let each = asm
        .tets
        .len()
        .div_ceil(rayon::current_num_threads().max(1))
        .max(1);
    let parts: Vec<Vec<Vec<V>>> = (0..asm.tets.len())
        .into_par_iter()
        .step_by(each)
        .map(|from| {
            let mut out = zero();
            let mut b = Vec::new();
            for ti in from..(from + each).min(asm.tets.len()) {
                let s = &asm.tets[ti];
                let geo = tet_geo(tet_nodes(mesh, s));
                let d = &asm.dof[ti];
                let ke = asm.eps[ti] * (k0 * k0);
                let mut t = vec![[[czero(); 3]; 3]; pairs.len()];
                for (l, wq) in &quad {
                    basis(&geo.g, l, asm.order, &mut b);
                    let field: Vec<(V, V)> = (sols.iter())
                        .map(|x| {
                            let mut f = ([czero(); 3], [czero(); 3]);
                            for (d, (e, c)) in d.iter().zip(&b) {
                                let Some(d) = d else { continue };
                                let v = x[*d as usize];
                                for i in 0..3 {
                                    f.0[i] += v * e[i];
                                    f.1[i] += v * c[i];
                                }
                            }
                            f
                        })
                        .collect();
                    let w = wq * geo.vol;
                    for ((q, p), t) in pairs.iter().zip(&mut t) {
                        let ((e, c), (eb, cb)) = (&field[*q], &field[*p]);
                        let all = -dotc(c, cb) - ke * dotc(e, eb);
                        for i in 0..3 {
                            for j in 0..3 {
                                let v = c[i] * cb[j]
                                    + c[j] * cb[i]
                                    + ke * (e[i] * eb[j] + e[j] * eb[i]);
                                t[i][j] += v * w;
                            }
                            t[i][i] += all * w;
                        }
                    }
                }
                for (t, out) in t.iter().zip(&mut out) {
                    give(out, s, &geo.g, t);
                }
            }
            out
        })
        .collect();
    let mut sum = zero();
    for part in parts {
        for (s, p) in sum.iter_mut().zip(part) {
            for (s, p) in s.iter_mut().zip(p) {
                (0..3).for_each(|i| s[i] += p[i]);
            }
        }
    }
    // The radiation walls: j k times E·E along the face.
    for (bf, k) in &asm.rad {
        let s = &asm.tets[bf.tet];
        let geo = tet_geo(tet_nodes(mesh, s));
        let (n, _, _) = tri_geo(face_nodes(mesh, &bf.f));
        let (area, tr) = face_traces(mesh, asm, bf);
        let d = &asm.dof[bf.tet];
        for (tr, (_, wq)) in tr.iter().zip(&Q_TRI4) {
            let field: Vec<V> = (sols.iter())
                .map(|x| {
                    let mut f = [czero(); 3];
                    for (i, e) in tr {
                        let Some(d) = d[*i] else { continue };
                        (0..3).for_each(|a| f[a] += x[d as usize] * e[a]);
                    }
                    f
                })
                .collect();
            let w = c64::new(0.0, k * area * wq);
            for ((q, p), out) in pairs.iter().zip(&mut sum) {
                let (e, eb) = (&field[*q], &field[*p]);
                let all = dotc(e, eb);
                let mut t = [[czero(); 3]; 3];
                for i in 0..3 {
                    for j in 0..3 {
                        t[i][j] = (-all * (n[i] * n[j]) - e[i] * eb[j] - e[j] * eb[i]) * w;
                    }
                    t[i][i] += all * w;
                }
                give(out, s, &geo.g, &t);
            }
        }
    }
    // From the matrix to S: a port's drive is jk0η0 times what reads its
    // voltage.
    for ((q, p), v) in pairs.iter().zip(&mut sum) {
        let r = (model.lumped[*q].r * model.lumped[*p].r).sqrt();
        let k = c64::new(-2.0 / r, 0.0) / c64::new(0.0, k0 * ETA0);
        v.iter_mut().flatten().for_each(|v| *v *= k);
    }
    Some(sum)
}

/// The factor's number type: f64, or f32 for half the memory (then
/// polished by GMRES).
/// The factor of a symmetric matrix by rows (both triangles), each value
/// `v` at position k of `a.val` taken as `val(k, v)`.
fn factor<T: Cx>(a: &Csr, val: impl Fn(usize, c64) -> c64) -> Result<SymFactor<T>, String> {
    let v: Vec<T> = (a.val.iter().enumerate())
        .map(|(k, &v)| T::of(val(k, v)))
        .collect();
    SymFactor::new(&a.ptr, &a.col, &v, &nd_order(a))
}

/// Whether a whole single-precision factor is cheap for its unknowns and
/// fits: so for long, thin models (a coupler's half at 551k: 31 s with a
/// factor, 416 s by p-multigrid, whose steps its flat cells also spoil).
/// Kept for the next frequency on the same mesh, whose memory the factor
/// then holds.
fn light(a: &Csr) -> bool {
    type Key = (usize, usize, u64);
    static LAST: std::sync::Mutex<Option<(Key, bool)>> = std::sync::Mutex::new(None);
    if a.n() > LIGHT_MAX {
        return false;
    }
    let mix = |h: u64, &c: &u32| (h ^ u64::from(c)).wrapping_mul(0x100_0000_01b3);
    let key = (a.n(), a.col.len(), a.col.iter().step_by(97).fold(7, mix));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, yes)) = *last {
        if k == key {
            return yes;
        }
    }
    let [size, work] = SymFactor::<c32>::cost(&a.ptr, &a.col, &nd_order(a));
    let bytes = 1.1 * size * std::mem::size_of::<c32>() as f64;
    let room = free_memory().is_none_or(|b| bytes < 0.65 * b as f64);
    let yes = room && work < LIGHT_WORK;
    if std::env::var_os("TRACE_FEM_TIME").is_some() {
        eprintln!(
            "  whole factor: {:.2} GB, {:.0} G products: {}",
            bytes * 1e-9,
            work * 1e-9,
            if yes { "taken" } else { "too much" }
        );
    }
    *last = Some((key, yes));
    yes
}

/// Solves the complex symmetric system (`trip`, both triangles given) for
/// each column of `rhs`, directly. When a double-precision factor does not
/// fit in memory, on one of half the size with GMRES to make up for it: a
/// 320k unknown antenna in a PML was killed for memory here. `grad` as
/// `iter_solve` takes it: without it a filter of 0.2 mm lines did not solve.
fn sym_solve(
    n: usize,
    trip: Csr,
    rhs: &faer::Mat<c64>,
    grad: &[Vec<(u32, f64)>],
) -> Result<Vec<Vec<c64>>, String> {
    let f = match factor::<c64>(&trip, |_, v| v) {
        Err(e) if e.starts_with(NO_ROOM) => {
            return iter_solve(n, trip, rhs, grad, &[], czero(), 1.0, None, Vec::new())
                .map_err(|i| format!("{i} ({e})"));
        }
        f => f?,
    };
    drop(trip);
    let mut x = rhs.clone();
    f.solve(&mut x);
    Ok((0..x.ncols())
        .map(|c| (0..n).map(|r| x[(r, c)]).collect())
        .collect())
}

/// A fill-reducing order of a symmetric pattern (rows of `csr`, both
/// triangles) by nested dissection: each part is split by a BFS level set
/// from a far node, thinned (`thin_separator`), the two halves ordered first and the separator last; parts under
/// `ND_LEAF` unknowns take faer's minimum degree. On 3D meshes this
/// fills far less than minimum degree over the whole matrix.
/// Returns new -> old.
fn nd_order(csr: &Csr) -> Vec<usize> {
    const ND_LEAF: usize = 4000;
    let n = csr.n();
    let mut out = vec![0usize; n];
    let mut stamp = vec![0u32; n];
    let mut level = vec![u32::MAX; n];
    // While a part is cut: its halves 0 and 1, the separator 2, else 3.
    let mut side = vec![3u8; n];
    let mut next_id = 1u32;
    // (nodes, first position)
    let mut stack: Vec<(Vec<u32>, usize)> = vec![((0..n as u32).collect(), 0)];
    let mut queue: Vec<u32> = Vec::new();
    // BFS inside the part stamped `id` from `s`: fills `level` and
    // `queue` (visit order); returns the last node reached.
    let bfs = |s: u32, id: u32, stamp: &[u32], level: &mut [u32], queue: &mut Vec<u32>| -> u32 {
        queue.clear();
        queue.push(s);
        level[s as usize] = 0;
        let mut h = 0;
        while h < queue.len() {
            let v = queue[h] as usize;
            h += 1;
            for &w in &csr.col[csr.ptr[v]..csr.ptr[v + 1]] {
                let wi = w as usize;
                if stamp[wi] == id && level[wi] == u32::MAX {
                    level[wi] = level[v] + 1;
                    queue.push(w);
                }
            }
        }
        *queue.last().unwrap()
    };
    while let Some((nodes, lo)) = stack.pop() {
        let id = next_id;
        next_id += 1;
        for &v in &nodes {
            stamp[v as usize] = id;
        }
        let leaf = |nodes: &[u32], out: &mut [usize]| {
            for (k, v) in amd_local(csr, nodes, id, &stamp).into_iter().enumerate() {
                out[lo + k] = v as usize;
            }
        };
        if nodes.len() <= ND_LEAF {
            leaf(&nodes, &mut out);
            continue;
        }
        // A far node: the last of a BFS, twice.
        let clear = |level: &mut [u32], q: &[u32]| {
            for &v in q {
                level[v as usize] = u32::MAX;
            }
        };
        let a = bfs(nodes[0], id, &stamp, &mut level, &mut queue);
        if queue.len() < nodes.len() {
            // Not connected: the part reached first, then the rest.
            let reached = queue.clone();
            clear(&mut level, &queue);
            let mut rest = Vec::with_capacity(nodes.len() - reached.len());
            for &v in &reached {
                stamp[v as usize] = u32::MAX;
            }
            for &v in &nodes {
                if stamp[v as usize] == id {
                    rest.push(v);
                }
            }
            let k = reached.len();
            stack.push((reached, lo));
            stack.push((rest, lo + k));
            continue;
        }
        clear(&mut level, &queue);
        let b = bfs(a, id, &stamp, &mut level, &mut queue);
        clear(&mut level, &queue);
        bfs(b, id, &stamp, &mut level, &mut queue);
        let depth = level[*queue.last().unwrap() as usize] as usize;
        let mut count = vec![0usize; depth + 1];
        for &v in &queue {
            count[level[v as usize] as usize] += 1;
        }
        // The smallest level that leaves neither side under a third.
        let third = nodes.len() / 3;
        let mut cum = 0;
        let mut cut = 0;
        let mut least = usize::MAX;
        for (l, &c) in count.iter().enumerate() {
            if cum.max(third) == cum && cum + c <= nodes.len() - third && c < least {
                (cut, least) = (l, c);
            }
            cum += c;
        }
        if cut == 0 {
            // None: the level where half the part is reached.
            let mut cum = 0;
            cut = (count.iter())
                .position(|&c| {
                    cum += c;
                    cum > nodes.len() / 2
                })
                .unwrap_or(0);
        }
        if cut == 0 || cut >= depth {
            clear(&mut level, &queue);
            leaf(&nodes, &mut out);
            continue;
        }
        let cut = cut as u32;
        let (mut left, mut right, mut sep) = (Vec::new(), Vec::new(), Vec::new());
        for &v in &queue {
            let l = level[v as usize];
            if l < cut {
                left.push(v);
            } else if l > cut {
                right.push(v);
            } else {
                // Only nodes next to the far side need to separate.
                let vi = v as usize;
                let touches = csr.col[csr.ptr[vi]..csr.ptr[vi + 1]]
                    .iter()
                    .any(|&w| stamp[w as usize] == id && level[w as usize] == cut + 1);
                if touches {
                    sep.push(v);
                } else {
                    left.push(v);
                }
            }
        }
        clear(&mut level, &queue);
        for &v in &left {
            side[v as usize] = 0;
        }
        for &v in &right {
            side[v as usize] = 1;
        }
        for &v in &sep {
            side[v as usize] = 2;
        }
        crate::symfac::thin_separator(&csr.ptr, &csr.col, &nodes, &mut side);
        left.clear();
        right.clear();
        sep.clear();
        for &v in &queue {
            match std::mem::replace(&mut side[v as usize], 3) {
                0 => left.push(v),
                1 => right.push(v),
                _ => sep.push(v),
            }
        }
        let (nl, nr) = (left.len(), right.len());
        for (k, &v) in sep.iter().enumerate() {
            out[lo + nl + nr + k] = v as usize;
        }
        stack.push((left, lo));
        stack.push((right, lo + nl));
    }
    out
}

/// Minimum degree order of the part `nodes` (stamped `id`) of `csr`.
fn amd_local(csr: &Csr, nodes: &[u32], id: u32, stamp: &[u32]) -> Vec<u32> {
    use faer::dyn_stack::{MemBuffer, MemStack};
    use faer::sparse::linalg::amd;
    use faer::sparse::SymbolicSparseColMatRef;
    let m = nodes.len();
    if m < 3 {
        return nodes.to_vec();
    }
    let mut local: HashMap<u32, u32> = HashMap::with_capacity(m);
    for (k, &v) in nodes.iter().enumerate() {
        local.insert(v, k as u32);
    }
    let mut cp = vec![0u32; m + 1];
    let mut ri: Vec<u32> = Vec::new();
    for (k, &v) in nodes.iter().enumerate() {
        let vi = v as usize;
        let start = ri.len();
        for &w in &csr.col[csr.ptr[vi]..csr.ptr[vi + 1]] {
            if stamp[w as usize] == id {
                ri.push(local[&w]);
            }
        }
        ri[start..].sort_unstable();
        cp[k + 1] = ri.len() as u32;
    }
    let a = SymbolicSparseColMatRef::new_checked(m, m, &cp, None, &ri);
    let mut perm = vec![0u32; m];
    let mut inv = vec![0u32; m];
    let mut mem = MemBuffer::new(amd::order_scratch::<u32>(m, ri.len()));
    match amd::order(
        &mut perm,
        &mut inv,
        a,
        Default::default(),
        MemStack::new(&mut mem),
    ) {
        Ok(_) => perm.iter().map(|&k| nodes[k as usize]).collect(),
        Err(_) => nodes.to_vec(),
    }
}

/// A sparse matrix by rows.
struct Csr {
    ptr: Vec<usize>,
    col: Vec<u32>,
    val: Vec<c64>,
}

impl Csr {
    /// From entries (duplicates add up).
    fn new(n: usize, mut trip: Vec<Triplet<usize, usize, c64>>) -> Csr {
        trip.sort_unstable_by_key(|t| (t.row, t.col));
        let mut ptr = vec![0usize; n + 1];
        let mut col: Vec<u32> = Vec::with_capacity(trip.len() / 2);
        let mut val: Vec<c64> = Vec::with_capacity(trip.len() / 2);
        let mut last = (usize::MAX, usize::MAX);
        for t in &trip {
            if (t.row, t.col) == last {
                *val.last_mut().unwrap() += t.val;
            } else {
                col.push(t.col as u32);
                val.push(t.val);
                ptr[t.row + 1] += 1;
                last = (t.row, t.col);
            }
        }
        for i in 0..n {
            ptr[i + 1] += ptr[i];
        }
        Csr { ptr, col, val }
    }

    fn n(&self) -> usize {
        self.ptr.len() - 1
    }

    /// The row of entry `k`.
    fn row_of(&self, k: usize) -> usize {
        self.ptr.partition_point(|&p| p <= k) - 1
    }

    /// The pattern of a FEM matrix: every two unknowns of a tetrahedron,
    /// values zero.
    fn pattern(n: usize, dof: &[Vec<Option<u32>>]) -> Csr {
        // Count first, then fill, then sort and squeeze each row.
        let mut cnt = vec![0usize; n + 1];
        for d in dof {
            let k = d.iter().flatten().count();
            for &a in d.iter().flatten() {
                cnt[a as usize + 1] += k;
            }
        }
        for i in 0..n {
            cnt[i + 1] += cnt[i];
        }
        let mut col = vec![0u32; cnt[n]];
        let mut fill = cnt.clone();
        for d in dof {
            for &a in d.iter().flatten() {
                for &c in d.iter().flatten() {
                    col[fill[a as usize]] = c;
                    fill[a as usize] += 1;
                }
            }
        }
        drop(fill);
        let mut ptr = vec![0usize; n + 1];
        let mut w = 0;
        for i in 0..n {
            let row = &mut col[cnt[i]..cnt[i + 1]];
            row.sort_unstable();
            let mut last = u32::MAX;
            let mut k = 0;
            for r in 0..row.len() {
                if row[r] != last {
                    last = row[r];
                    row[k] = last;
                    k += 1;
                }
            }
            col.copy_within(cnt[i]..cnt[i] + k, w);
            w += k;
            ptr[i + 1] = w;
        }
        col.truncate(w);
        col.shrink_to_fit();
        let val = vec![czero(); w];
        Csr { ptr, col, val }
    }

    /// Where entry (i, j) is kept (it must be in the pattern).
    fn at(&self, i: u32, j: u32) -> usize {
        let (a, b) = (self.ptr[i as usize], self.ptr[i as usize + 1]);
        a + self.col[a..b]
            .binary_search(&j)
            .expect("entry outside the matrix pattern")
    }

    fn add(&mut self, i: u32, j: u32, v: c64) {
        let k = self.at(i, j);
        self.val[k] += v;
    }

    /// Y = A X for several columns in one pass over the matrix.
    fn mul_many(&self, xs: &[&[c64]], ys: &mut [Vec<c64>]) {
        let (n, k) = (self.n(), xs.len());
        if k == 1 {
            return self.mul(xs[0], &mut ys[0]);
        }
        let mut x = vec![czero(); n * k];
        x.par_chunks_mut(k * 4096)
            .enumerate()
            .for_each(|(b, part)| {
                for (i, row) in part.chunks_mut(k).enumerate() {
                    let r = b * 4096 + i;
                    row.iter_mut().zip(xs).for_each(|(a, x)| *a = x[r]);
                }
            });
        let mut y = vec![czero(); n * k];
        y.par_chunks_mut(k * 4096)
            .enumerate()
            .for_each(|(b, part)| {
                for (i, acc) in part.chunks_mut(k).enumerate() {
                    let r = b * 4096 + i;
                    for p in self.ptr[r]..self.ptr[r + 1] {
                        let (v, c) = (self.val[p], self.col[p] as usize * k);
                        for (a, q) in acc.iter_mut().zip(&x[c..c + k]) {
                            *a += v * q;
                        }
                    }
                }
            });
        ys.par_iter_mut().enumerate().for_each(|(j, yj)| {
            yj.iter_mut()
                .zip(y.iter().skip(j).step_by(k))
                .for_each(|(a, b)| *a = *b);
        });
    }

    /// y = A x, rows split over the threads.
    fn mul(&self, x: &[c64], y: &mut [c64]) {
        y.par_chunks_mut(4096).enumerate().for_each(|(k, ys)| {
            for (i, yi) in ys.iter_mut().enumerate() {
                let r = k * 4096 + i;
                let mut acc = czero();
                for p in self.ptr[r]..self.ptr[r + 1] {
                    acc += self.val[p] * x[self.col[p] as usize];
                }
                *yi = acc;
            }
        });
    }
}

/// Part of a matrix by rows in single precision, for the preconditioner.
struct Part {
    ptr: Vec<usize>,
    col: Vec<u32>,
    val: Vec<c32>,
}

impl Part {
    /// The rows `rows` of `a`, each column taken where `to` places it
    /// (`u32::MAX`: left out), without the diagonal.
    fn of(a: &Csr, rows: &[u32], to: &[u32]) -> Part {
        let cols = |r: u32| (a.ptr[r as usize]..a.ptr[r as usize + 1]).map(|p| (p, a.col[p]));
        let keep = move |r: u32, c: u32| c != r && to[c as usize] != u32::MAX;
        let mut ptr = vec![0usize; rows.len() + 1];
        for (i, &r) in rows.iter().enumerate() {
            ptr[i + 1] = ptr[i] + cols(r).filter(|&(_, c)| keep(r, c)).count();
        }
        let mut col = Vec::with_capacity(ptr[rows.len()]);
        let mut val = Vec::with_capacity(ptr[rows.len()]);
        for &r in rows {
            for (p, c) in cols(r).filter(|&(_, c)| keep(r, c)) {
                col.push(to[c as usize]);
                val.push(single(a.val[p]));
            }
        }
        Part { ptr, col, val }
    }

    /// Y -= A X, for `k` columns side by side (row after row).
    fn take(&self, x: &[c32], y: &mut [c32], k: usize) {
        y.par_chunks_mut(2048 * k).enumerate().for_each(|(b, ys)| {
            for (i, yi) in ys.chunks_exact_mut(k).enumerate() {
                self.row(b * 2048 + i, yi, |c| &x[c * k..c * k + k]);
            }
        });
    }

    /// acc -= row r of A times X, whose rows `x` gives.
    #[inline(always)]
    fn row<'a>(&self, r: usize, acc: &mut [c32], x: impl Fn(usize) -> &'a [c32]) {
        let at = self.ptr[r]..self.ptr[r + 1];
        for (&c, v) in self.col[at.clone()].iter().zip(&self.val[at]) {
            for (a, q) in acc.iter_mut().zip(x(c as usize)) {
                *a -= v * q;
            }
        }
    }
}

fn single(v: c64) -> c32 {
    c32::new(v.re as f32, v.im as f32)
}

fn double(v: c32) -> c64 {
    c64::new(v.re as f64, v.im as f64)
}

/// Gauss-Seidel over the second-order unknowns, in single precision. They
/// are gathered into compact blocks (neighbours lie close in memory), and
/// the blocks coloured so that no two of a colour touch: those are swept at
/// once. It is plain Gauss-Seidel in another order. (Blocks all at once,
/// each on the others' old values, stalled GMRES.)
struct Smoother {
    /// The unknown each row is: colour by colour, block by block.
    high: Vec<u32>,
    hh: Part,
    hw: Part,
    wh: Part,
    inv: Vec<c32>,
    /// Each colour's blocks: where they start, and the end.
    colours: Vec<Vec<usize>>,
}

impl Smoother {
    fn new(a: &Csr, is_w: &[bool], wl: &[u32], loc: &[u32]) -> Smoother {
        let n = a.n();
        let nh = n - wl.len();
        // By the size alone, so the result does not hang on the machine.
        let size = (nh / 256).clamp(200, 2000);
        let near = |r: u32| {
            let r = r as usize;
            (a.col[a.ptr[r]..a.ptr[r + 1]].iter().copied()).filter(|&c| !is_w[c as usize])
        };
        // Blocks: walk outward from a seed until full, then on from what
        // the walk had reached.
        let mut block = vec![u32::MAX; n];
        let mut blocks: Vec<Vec<u32>> = Vec::new();
        let mut edge: Vec<u32> = Vec::new();
        let mut next = 0;
        loop {
            let seed = loop {
                match edge.pop() {
                    Some(s) if block[s as usize] == u32::MAX => break Some(s),
                    Some(_) => {}
                    None => {
                        while next < n && (is_w[next] || block[next] != u32::MAX) {
                            next += 1;
                        }
                        break (next < n).then_some(next as u32);
                    }
                }
            };
            let Some(seed) = seed else { break };
            let b = blocks.len() as u32;
            let mut own = vec![seed];
            block[seed as usize] = b;
            let mut head = 0;
            while head < own.len() {
                for c in near(own[head]) {
                    if block[c as usize] == u32::MAX {
                        if own.len() < size {
                            block[c as usize] = b;
                            own.push(c);
                        } else {
                            edge.push(c);
                        }
                    }
                }
                head += 1;
            }
            blocks.push(own);
        }
        // The first colour no neighbour has.
        let mut colour = vec![usize::MAX; blocks.len()];
        let mut by: Vec<Vec<usize>> = Vec::new();
        for (b, own) in blocks.iter().enumerate() {
            let mut taken = vec![false; by.len() + 1];
            for c in own.iter().flat_map(|&r| near(r)) {
                if let Some(t) = taken.get_mut(colour[block[c as usize] as usize]) {
                    *t = true;
                }
            }
            let c = taken.iter().position(|t| !t).unwrap_or(by.len());
            if c == by.len() {
                by.push(Vec::new());
            }
            colour[b] = c;
            by[c].push(b);
        }
        let mut high: Vec<u32> = Vec::with_capacity(nh);
        let mut colours = Vec::with_capacity(by.len());
        for bs in &by {
            let mut starts = vec![high.len()];
            for &b in bs {
                high.extend(&blocks[b]);
                starts.push(high.len());
            }
            colours.push(starts);
        }
        let mut place = vec![u32::MAX; n];
        for (k, &r) in high.iter().enumerate() {
            place[r as usize] = k as u32;
        }
        let inv = (high.iter())
            .map(|&r| {
                let v = a.val[a.at(r, r)];
                if v.norm() > 1e-300 {
                    single(c64::new(1.0, 0.0) / v)
                } else {
                    c32::new(0.0, 0.0)
                }
            })
            .collect();
        Smoother {
            hh: Part::of(a, &high, &place),
            hw: Part::of(a, &high, loc),
            wh: Part::of(a, wl, &place),
            high,
            inv,
            colours,
        }
    }

    /// One sweep of A Z = R (`k` columns side by side), through the rows
    /// or back.
    fn sweep(&self, r: &[c32], z: &mut [c32], k: usize, back: bool) {
        for i in 0..self.colours.len() {
            let i = if back { self.colours.len() - 1 - i } else { i };
            let starts = &self.colours[i];
            let (lo, hi) = (starts[0], starts[starts.len() - 1]);
            let (before, rest) = z.split_at_mut(lo * k);
            let (mut mine, after) = rest.split_at_mut((hi - lo) * k);
            let mut own = Vec::with_capacity(starts.len() - 1);
            for w in starts.windows(2) {
                let (part, more) = mine.split_at_mut((w[1] - w[0]) * k);
                own.push((w[0], part));
                mine = more;
            }
            let (before, after) = (&*before, &*after);
            own.into_par_iter().for_each(|(at, own)| {
                let mut acc = vec![c32::new(0.0, 0.0); k];
                let len = own.len() / k;
                let mut step = |i: usize| {
                    let row = at + i;
                    acc.copy_from_slice(&r[row * k..row * k + k]);
                    self.hh.row(row, &mut acc, |c| {
                        let (from, c) = if c < lo {
                            (before, c)
                        } else if c >= hi {
                            (after, c - hi)
                        } else {
                            (&*own, c - at)
                        };
                        &from[c * k..c * k + k]
                    });
                    for (z, a) in own[i * k..i * k + k].iter_mut().zip(&acc) {
                        *z = a * self.inv[row];
                    }
                };
                if back {
                    (0..len).rev().for_each(&mut step);
                } else {
                    (0..len).for_each(&mut step);
                }
            });
        }
    }
}

/// The iterative solvers' relative residual (TRACE_FEM_TOL to try
/// others). 1e-7, not 1e-9 (2026-12-17): patch245 through its -24 dB dip
/// read the same S to 3e-8 even at 1e-6, in 40% fewer iterations; 1e-7
/// keeps a margin for larger, worse-conditioned models.
fn gmres_tol() -> f64 {
    std::env::var("TRACE_FEM_TOL")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1e-7)
}

/// Takes from `w` its part along each of `v` (unit vectors, orthogonal to
/// each other) and returns how much of each there was. All at once, and
/// twice over, which is as good as one after the other and reads memory in
/// blocks on every thread.
fn orthogonal(v: &[Vec<c32>], w: &mut [c64]) -> Vec<c64> {
    const B: usize = 2048;
    let mut out = vec![czero(); v.len()];
    for _ in 0..2 {
        let h = (w.par_chunks(B).enumerate())
            .map(|(b, w)| {
                let of = |v: &Vec<c32>| -> c64 {
                    let v = &v[b * B..b * B + w.len()];
                    v.iter().zip(w).map(|(p, q)| double(*p).conj() * q).sum()
                };
                v.iter().map(of).collect::<Vec<c64>>()
            })
            .collect::<Vec<_>>();
        let h: Vec<c64> = (0..v.len())
            .map(|j| h.iter().map(|part| part[j]).sum())
            .collect();
        w.par_chunks_mut(B).enumerate().for_each(|(b, w)| {
            for (v, h) in v.iter().zip(&h) {
                let v = &v[b * B..b * B + w.len()];
                w.iter_mut().zip(v).for_each(|(a, q)| *a -= h * double(*q));
            }
        });
        out.iter_mut().zip(&h).for_each(|(a, b)| *a += b);
    }
    out
}

/// Right-preconditioned restarted GMRES for A x = b, for several
/// right-hand sides in step, so the preconditioner works on all of them
/// at once (`m` maps a batch of vectors to M⁻¹ of each; it must be the
/// same linear map every time). Only the Krylov basis is kept, not its
/// preconditioned copy: each cycle ends with one more M⁻¹ (x += M⁻¹ V y),
/// half the memory of flexible GMRES. To a relative residual of `tol`;
/// returns each system's iterations, or an error.
fn gmres(
    a: &Csr,
    m: &dyn Fn(&[&[c64]]) -> Vec<Vec<c64>>,
    bs: &[Vec<c64>],
    xs: &mut [Vec<c64>],
    tol: f64,
    max_it: usize,
) -> Result<Vec<usize>, String> {
    let restart: usize = std::env::var("TRACE_FEM_RESTART")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            // Long cycles, as far as 1 GB of basis goes: a Vivaldi in a PML
            // took 253 steps in cycles of 150 and did not get there in 600
            // of 25.
            let each = a.n() * bs.len() * std::mem::size_of::<c32>();
            ((1usize << 30) / each.max(1)).clamp(25, 150)
        });
    struct St {
        /// The basis, in single precision: the restarts' true residuals
        /// make up for it, at half the memory.
        v: Vec<Vec<c32>>,
        h: Vec<Vec<c64>>,
        cs: Vec<c64>,
        sn: Vec<c64>,
        g: Vec<c64>,
        k: usize,
        it: usize,
        bn: f64,
        done: bool,
        open: bool,
    }
    let n = a.n();
    let norm = |v: &[c64]| v.iter().map(|z| z.norm_sqr()).sum::<f64>().sqrt();
    let mut st: Vec<St> = bs
        .iter()
        .map(|b| St {
            v: Vec::new(),
            h: Vec::new(),
            cs: Vec::new(),
            sn: Vec::new(),
            g: Vec::new(),
            k: 0,
            it: 0,
            bn: norm(b).max(1e-300),
            done: false,
            open: false,
        })
        .collect();
    let mut tmp = vec![czero(); n];
    loop {
        // Restart: true residuals.
        for (i, s) in st.iter_mut().enumerate() {
            if s.done {
                continue;
            }
            a.mul(&xs[i], &mut tmp);
            let r: Vec<c64> = bs[i].iter().zip(&tmp).map(|(p, q)| p - q).collect();
            let beta = norm(&r);
            if beta / s.bn < tol {
                s.done = true;
                continue;
            }
            // Stalled just short of the target (f32 factor round-off on
            // a big, tangled model): still far below what moves S.
            if s.it >= max_it && beta / s.bn < 1e-4 {
                s.done = true;
                continue;
            }
            if s.it >= max_it {
                return Err(format!(
                    "iterative solver: residual {:.1e} after {} iterations",
                    beta / s.bn,
                    s.it
                ));
            }
            s.v = vec![r.iter().map(|q| single(q / beta)).collect()];
            s.h = vec![vec![czero(); restart]; restart + 1];
            s.cs = vec![czero(); restart];
            s.sn = vec![czero(); restart];
            s.g = vec![czero(); restart + 1];
            s.g[0] = c64::new(beta, 0.0);
            s.k = 0;
            s.open = true;
        }
        if st.iter().all(|s| s.done) {
            return Ok(st.iter().map(|s| s.it).collect());
        }
        // Each finished cycle's V y, for one batched M⁻¹ at the end.
        let mut pend: Vec<(usize, Vec<c64>)> = Vec::new();
        while st.iter().any(|s| s.open) {
            let act: Vec<usize> = (0..st.len()).filter(|&i| st[i].open).collect();
            let zb = {
                let vs: Vec<Vec<c64>> = (act.iter())
                    .map(|&i| st[i].v[st[i].k].iter().map(|&v| double(v)).collect())
                    .collect();
                m(&vs.iter().map(|v| &v[..]).collect::<Vec<_>>())
            };
            let mut ws = vec![vec![czero(); n]; act.len()];
            a.mul_many(&zb.iter().map(|z| &z[..]).collect::<Vec<_>>(), &mut ws);
            drop(zb);
            for (&i, mut w) in act.iter().zip(ws) {
                let s = &mut st[i];
                let k = s.k;
                let h = orthogonal(&s.v, &mut w);
                for (j, hj) in h.into_iter().enumerate() {
                    s.h[j][k] = hj;
                }
                let wn = norm(&w);
                s.h[k + 1][k] = c64::new(wn, 0.0);
                for j in 0..k {
                    let t = s.cs[j].conj() * s.h[j][k] + s.sn[j].conj() * s.h[j + 1][k];
                    s.h[j + 1][k] = -s.sn[j] * s.h[j][k] + s.cs[j] * s.h[j + 1][k];
                    s.h[j][k] = t;
                }
                let (p, q) = (s.h[k][k], s.h[k + 1][k]);
                let d = (p.norm_sqr() + q.norm_sqr()).sqrt().max(1e-300);
                s.cs[k] = p / d;
                s.sn[k] = q / d;
                s.h[k][k] = c64::new(d, 0.0);
                s.h[k + 1][k] = czero();
                s.g[k + 1] = -s.sn[k] * s.g[k];
                s.g[k] = s.cs[k].conj() * s.g[k];
                s.it += 1;
                s.k += 1;
                if s.it.is_multiple_of(25) && std::env::var_os("TRACE_FEM_MESH").is_some() {
                    eprintln!("  gmres {}: residual {:.1e}", s.it, s.g[s.k].norm() / s.bn);
                }
                if s.k < restart && s.it < max_it && s.g[s.k].norm() / s.bn >= tol && wn > 1e-300 {
                    s.v.push(w.iter().map(|q| single(q / wn)).collect());
                    continue;
                }
                // End of the cycle: x += Z y.
                s.open = false;
                let kk = s.k;
                let mut y = vec![czero(); kk];
                for r in (0..kk).rev() {
                    let mut acc = s.g[r];
                    for j in r + 1..kk {
                        acc -= s.h[r][j] * y[j];
                    }
                    y[r] = acc / s.h[r][r];
                }
                let mut u = vec![czero(); n];
                for (j, yj) in y.iter().enumerate() {
                    for (ui, vi) in u.iter_mut().zip(&s.v[j]) {
                        *ui += yj * double(*vi);
                    }
                }
                s.v.clear();
                s.v.shrink_to_fit();
                pend.push((i, u));
            }
        }
        if !pend.is_empty() {
            let zs = {
                let us: Vec<&[c64]> = pend.iter().map(|p| &p.1[..]).collect();
                m(&us)
            };
            for ((i, _), z) in pend.iter().zip(zs) {
                for (xi, zi) in xs[*i].iter_mut().zip(&z) {
                    *xi += zi;
                }
            }
        }
    }
}

/// The gradient of each free node's hat function, as Whitney unknowns
/// (∇λm is the sum of the Whitney functions of the edges at m, +1 where
/// the edge points into m), then (second order) each edge-gradient
/// function. Nodes touching a PEC edge are left out.
fn node_gradients(asm: &Assembled) -> Vec<Vec<(u32, f64)>> {
    let nn = asm
        .tets
        .iter()
        .flatten()
        .map(|&v| v as usize + 1)
        .max()
        .unwrap_or(0);
    let mut cols: Vec<Vec<(u32, f64)>> = vec![Vec::new(); nn];
    let mut bad = vec![false; nn];
    for (t, d) in asm.tets.iter().zip(&asm.dof) {
        for (k, &(i, j)) in LOCAL_EDGES.iter().enumerate() {
            let (a, b) = (t[i] as usize, t[j] as usize);
            match d[k] {
                Some(e) => {
                    cols[a].push((e, -1.0));
                    cols[b].push((e, 1.0));
                }
                None => {
                    bad[a] = true;
                    bad[b] = true;
                }
            }
        }
    }
    let mut out: Vec<Vec<(u32, f64)>> = cols
        .into_iter()
        .zip(bad)
        .filter(|(c, b)| !b && !c.is_empty())
        .map(|(mut c, _)| {
            c.sort_unstable_by_key(|x| x.0);
            c.dedup_by_key(|x| x.0);
            c
        })
        .collect();
    // Second order: the edge functions ∇(λiλj) are gradients already.
    if asm.order >= 2 {
        let mut seen = vec![false; asm.n];
        for d in &asm.dof {
            for e in d[6..12].iter().flatten() {
                if !std::mem::replace(&mut seen[*e as usize], true) {
                    out.push(vec![(*e, 1.0)]);
                }
            }
        }
    }
    out
}

/// The iterative solver's single-precision factor, kept between sweep
/// points that share its frequency.
pub struct Precond {
    f: f64,
    n: usize,
    d: Vec<f64>,
    m: SymFactor<c32>,
    /// The factor is of the first-order (Whitney) unknowns only: the
    /// p-multigrid preconditioner (`pmg_solve`).
    pmg: bool,
}

/// The most power any one excitation sends out over all ports, Σ|S|² down a
/// column (power waves): at most 1 for a passive model.
fn max_column_power(s: &[c64]) -> f64 {
    let n = (s.len() as f64).sqrt().round() as usize;
    (0..n)
        .map(|c| (0..n).map(|r| s[r * n + c].norm_sqr()).sum::<f64>())
        .fold(0.0, f64::max)
}

/// The share of the unknowns the port refinement before the passes may
/// use.
const PORT_SHARE: f64 = 0.5;

/// Above this, a solved point counts as not passive (discretisation noise
/// stays well under it).
const PASSIVE_TOL: f64 = 1.02;

/// An interpolating sweep solves at least this many points of a band
/// before it trusts two good guesses in a row.
const INTERP_MIN: usize = 7;

/// The solved points from `lo` to `hi` GHz.
fn band_points(solved: &[(f64, Vec<c64>, Vec<PortInfo>)], lo: f64, hi: f64) -> usize {
    let inside = |f: f64| f >= lo - 1e-9 && f <= hi + 1e-9;
    solved.iter().filter(|p| inside(p.0)).count()
}

/// Floater-Hormann rational interpolation (degree up to 3) of y over the
/// sorted nodes x, at t.
fn fh_weights(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    let d = 3.min(n.saturating_sub(1));
    (0..n)
        .map(|k| {
            let mut w = 0.0;
            for i in k.saturating_sub(d)..=k.min(n - 1 - d) {
                let mut p = 1.0;
                for j in i..=i + d {
                    if j != k {
                        p /= (x[k] - x[j]).abs();
                    }
                }
                w += p;
            }
            if (k as i64 - d as i64) % 2 != 0 {
                -w
            } else {
                w
            }
        })
        .collect()
}

/// S over the solved points: a rational function with one denominator for
/// all of S (AAA, Nakatsukasa, Sète and Trefethen 2018), so a resonance is
/// a pole of its own, plus what that leaves at the solved points through
/// Floater-Hormann. Floater-Hormann alone, whose denominator knows nothing
/// of the poles, read a -27.5 dB patch null as -23 dB from 20 exact points
/// and rippled 0.01-0.02 across the band; this needs 9 for 0.0004.
struct Interp {
    x: Vec<f64>,
    y: Vec<Vec<c64>>,
    /// The points the rational function goes through, and their weights.
    support: Vec<usize>,
    w: Vec<c64>,
    /// Floater-Hormann weights, and what the rational function misses by.
    fh: Vec<f64>,
    left: Vec<Vec<c64>>,
}

impl Interp {
    fn new(solved: &[(f64, Vec<c64>, Vec<PortInfo>)]) -> Interp {
        /// Close enough: well over the solver's noise, well under what a
        /// sweep is asked for.
        const FIT: f64 = 1e-5;
        let x: Vec<f64> = solved.iter().map(|p| p.0).collect();
        let y: Vec<Vec<c64>> = solved.iter().map(|p| p.1.clone()).collect();
        let (n, m) = (x.len(), y[0].len());
        let mut out = Interp {
            fh: fh_weights(&x),
            left: Vec::new(),
            support: Vec::new(),
            w: Vec::new(),
            x,
            y,
        };
        let mean: Vec<c64> = (0..m)
            .map(|k| out.y.iter().map(|v| v[k]).sum::<c64>() / n as f64)
            .collect();
        let mut fit = vec![mean; n];
        for _ in 0..(n / 2).max(1) {
            // The next support point: where the fit is worst.
            let miss = |i: usize| -> f64 {
                let d = |k: usize| (out.y[i][k] - fit[i][k]).norm();
                (0..m).map(d).fold(0.0, f64::max)
            };
            let Some(worst) = (0..n)
                .filter(|i| !out.support.contains(i))
                .max_by(|&a, &b| miss(a).total_cmp(&miss(b)))
            else {
                break;
            };
            if !out.support.is_empty() && miss(worst) < FIT {
                break;
            }
            out.support.push(worst);
            let rest: Vec<usize> = (0..n).filter(|i| !out.support.contains(i)).collect();
            let sup = &out.support;
            if sup.len() == 1 || rest.is_empty() {
                out.w = vec![c64::new(1.0, 0.0); sup.len()];
            } else {
                // Least squares over the other points: the last right
                // singular vector of the Loewner matrix.
                let l = faer::Mat::<c64>::from_fn(rest.len() * m, sup.len(), |r, c| {
                    let (i, k) = (rest[r / m], r % m);
                    (out.y[i][k] - out.y[sup[c]][k]) / (out.x[i] - out.x[sup[c]])
                });
                // (Thin: all of U is entries squared, 9 GB for 54 ports.)
                let Ok(svd) = l.thin_svd() else { break };
                let v = svd.V();
                out.w = (0..sup.len()).map(|c| v[(c, sup.len() - 1)]).collect();
            }
            for i in 0..n {
                fit[i] = out.rational(out.x[i]);
            }
        }
        out.left = (0..n)
            .map(|i| (0..m).map(|k| out.y[i][k] - fit[i][k]).collect())
            .collect();
        out
    }

    fn rational(&self, f: f64) -> Vec<c64> {
        if let Some(&i) = self
            .support
            .iter()
            .find(|&&i| (self.x[i] - f).abs() < 1e-12)
        {
            return self.y[i].clone();
        }
        let mut num = vec![czero(); self.y[0].len()];
        let mut den = czero();
        for (&i, w) in self.support.iter().zip(&self.w) {
            let c = *w / (f - self.x[i]);
            den += c;
            for (o, v) in num.iter_mut().zip(&self.y[i]) {
                *o += *v * c;
            }
        }
        num.iter().map(|v| *v / den).collect()
    }

    /// S at `f`; at a solved point, the solved S.
    fn at(&self, f: f64) -> Vec<c64> {
        if let Some(i) = self.x.iter().position(|x| (x - f).abs() < 1e-12) {
            return self.y[i].clone();
        }
        let mut num = vec![czero(); self.y[0].len()];
        let mut den = 0.0;
        for ((x, v), w) in self.x.iter().zip(&self.left).zip(&self.fh) {
            let c = w / (f - x);
            den += c;
            for (o, v) in num.iter_mut().zip(v) {
                *o += v * c;
            }
        }
        self.rational(f)
            .iter()
            .zip(&num)
            .map(|(a, b)| a + b / den)
            .collect()
    }
}

/// Port modes at `f`: linear between the solved points.
fn interp_info(solved: &[(f64, Vec<c64>, Vec<PortInfo>)], f: f64) -> Vec<PortInfo> {
    let k = solved
        .partition_point(|p| p.0 < f)
        .clamp(1, solved.len().max(2) - 1);
    if solved.len() == 1 {
        return solved[0].2.clone();
    }
    let (a, b) = (&solved[k - 1], &solved[k]);
    let t = ((f - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    a.2.iter()
        .zip(&b.2)
        .map(|(p, q)| PortInfo {
            z0: p.z0 + (q.z0 - p.z0) * t,
            eeff: p.eeff + (q.eeff - p.eeff) * t,
            beta: p.beta + (q.beta - p.beta) * t,
        })
        .collect()
}

/// The frequency whose factor preconditions a sweep point at `f`: the
/// adaptive frequency, or for points below 40% of it (where single
/// precision loses too much of the static field), 40% of it.
/// TRACE_FEM_FPRE sets the share; TRACE_FEM_ANCHOR=0 factors every point.
fn anchor(f: f64, f_adapt: f64) -> f64 {
    let env = |k: &str, d: f64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let lo = env("TRACE_FEM_FPRE", 0.4) * f_adapt;
    if env("TRACE_FEM_ANCHOR", 1.0) == 0.0 {
        return f.max(lo);
    }
    if f >= lo {
        f_adapt
    } else {
        lo
    }
}

/// The factor a sweep point uses: the one held when its frequency is
/// within a tenth of the point's (few GMRES steps), else a new one at
/// the point itself. A factor far off (the 6 GHz one at 0.1 GHz) costs
/// many times its own price in iterations (DAC39RF12 EVM cut-out: 470 s
/// against about 20 s to factor). TRACE_FEM_ANCHOR=1 keeps the older
/// two-anchor rule.
fn near_anchor(f: f64, f_adapt: f64, held: Option<f64>) -> f64 {
    if std::env::var("TRACE_FEM_ANCHOR").is_ok_and(|v| v == "1") {
        return anchor(f, f_adapt);
    }
    match held {
        Some(h) if h > 0.0 && f > 0.0 && (f / h) > 0.9 && (f / h) < 1.12 => h,
        // Never below the older low anchor (0.4 of the adaptive
        // frequency): lower, the single-precision factor breaks down (the
        // DAC cut-out's 0.1 and 0.66 GHz points: residual NaN, then a
        // direct solve that ran out of RAM on a 15 GB PC).
        _ => f.max(0.4 * f_adapt),
    }
}

/// Solves with the factor in single precision (half the memory of the
/// direct solve), polished to double precision by preconditioned GMRES.
/// `grad` (node gradients) adds an exact correction on the gradient
/// fields, which single precision loses at low frequencies (there they
/// are k² smaller than the rest of the matrix).
fn iter_solve(
    n: usize,
    trip: Csr,
    rhs: &faer::Mat<c64>,
    grad: &[Vec<(u32, f64)>],
    emass: &[[f32; 2]],
    shift: c64,
    f_pre: f64,
    cache: Option<&mut Option<Precond>>,
    first: Vec<Vec<c64>>,
) -> Result<Vec<Vec<c64>>, String> {
    let mut local = None;
    let slot = cache.unwrap_or(&mut local);
    if slot
        .as_ref()
        .is_some_and(|p| p.n != n || (p.f - f_pre).abs() > 1e-9 || p.pmg)
    {
        *slot = None;
    }
    let mut trip = trip;
    if slot.is_none() {
        // Scale to a unit diagonal first (D A D): the basis functions
        // differ widely in size, and single precision keeps far more of
        // the small-eigenvalue (low-frequency, gradient) part of a
        // balanced matrix.
        let mut diag = vec![0.0f64; n];
        for r in 0..n {
            for k in trip.ptr[r]..trip.ptr[r + 1] {
                if trip.col[k] as usize == r {
                    diag[r] += trip.val[k].norm();
                }
            }
        }
        let d: Vec<f64> = diag
            .iter()
            .map(|&v| if v > 1e-300 { 1.0 / v.sqrt() } else { 1.0 })
            .collect();
        // The factor: of A + shift·εM (A at the preconditioner's
        // frequency, where single precision still holds the gradient
        // fields).
        // In place: scale and shift, factor, then take the shift off.
        let em = |i: usize| {
            emass
                .get(i)
                .map_or(czero(), |m| c64::new(m[0] as f64, m[1] as f64))
        };
        // Rows of each entry, for the scaling.
        let row_of = |k: usize| trip.ptr.partition_point(|&p| p <= k) - 1;
        // Single precision can break down on a pivot (the DAC39RF12 EVM
        // cut-out with a finely meshed port face: every unknown NaN):
        // check the factor on a test vector, and if it fails factor again
        // with a little loss in the shift (a shifted-Laplacian
        // preconditioner; GMRES still solves the lossless matrix).
        let kp = 2.0 * std::f64::consts::PI * f_pre * 1e9 / C0;
        let mut made = None;
        for alpha in [0.0, 0.02, 0.1, 0.5] {
            let sh = shift - c64::new(0.0, alpha * kp * kp);
            let m = factor::<c32>(&trip, |k, v| {
                (v + sh * em(k)) * (d[row_of(k)] * d[trip.col[k] as usize])
            })?;
            let mut t = faer::Mat::<c64>::from_fn(n, 1, |r, _| c64::new(1.0, (r % 7) as f64 * 0.1));
            m.solve(&mut t);
            if (0..n).all(|r| t[(r, 0)].re.is_finite() && t[(r, 0)].im.is_finite()) {
                if alpha > 0.0 && std::env::var_os("TRACE_FEM_MESH").is_some() {
                    eprintln!("  preconditioner: single precision broke down, refactored with loss {alpha}");
                }
                made = Some(m);
                break;
            }
        }
        let m = made.ok_or("the preconditioner's factor broke down (NaN)")?;
        *slot = Some(Precond {
            f: f_pre,
            n,
            d,
            m,
            pmg: false,
        });
    }
    if let Some(pc) = slot.as_ref() {
        for r in 0..n {
            for k in trip.ptr[r]..trip.ptr[r + 1] {
                trip.val[k] *= pc.d[r] * pc.d[trip.col[k] as usize];
            }
        }
    }
    let Some(pc) = slot.as_ref() else {
        return Err("no preconditioner".into());
    };
    let (d, m) = (&pc.d, &pc.m);
    let a = trip;
    // Gradient space in the scaled unknowns: G' = D⁻¹ G; S = G'ᵀ A' G'.
    let g: Vec<Vec<(u32, f64)>> = grad
        .iter()
        .map(|c| c.iter().map(|&(e, sg)| (e, sg / d[e as usize])).collect())
        .collect();
    let mut owner: Vec<[(u32, f64); 2]> = vec![[(u32::MAX, 0.0); 2]; n];
    for (m, c) in g.iter().enumerate() {
        for &(e, w) in c {
            let o = &mut owner[e as usize];
            let k = if o[0].0 == u32::MAX { 0 } else { 1 };
            o[k] = (m as u32, w);
        }
    }
    let mut st: Vec<Triplet<usize, usize, c64>> = Vec::new();
    for r in 0..n {
        for &(mr, wr) in &owner[r] {
            if mr == u32::MAX {
                continue;
            }
            for p in a.ptr[r]..a.ptr[r + 1] {
                for &(mc, wc) in &owner[a.col[p] as usize] {
                    if mc != u32::MAX {
                        st.push(Triplet::new(mr as usize, mc as usize, a.val[p] * (wr * wc)));
                    }
                }
            }
        }
    }
    drop(owner);
    let ng = g.len();
    let tm = std::time::Instant::now();
    let tlog = |what: &str| {
        if std::env::var_os("TRACE_FEM_TIME").is_some() {
            eprintln!(
                "  t   {what}: {:.1} s, {} MB",
                tm.elapsed().as_secs_f64(),
                rss_mb()
            );
        }
    };
    tlog("factor+csr+coarse matrix");
    let sf = if ng > 0 {
        Some(factor::<c64>(&Csr::new(ng, st), |_, v| v)?)
    } else {
        None
    };
    // G S⁻¹ Gᵀ on a batch, added into zs.
    let coarse = |rs: &[&[c64]], zs: &mut [Vec<c64>]| {
        let Some(sf) = &sf else { return };
        let mut q = faer::Mat::<c64>::from_fn(ng, rs.len(), |m, c| {
            g[m].iter().map(|&(e, w)| rs[c][e as usize] * w).sum()
        });
        sf.solve(&mut q);
        for (c, z) in zs.iter_mut().enumerate() {
            for (m, col) in g.iter().enumerate() {
                let qm = q[(m, c)];
                for &(e, w) in col {
                    z[e as usize] += qm * w;
                }
            }
        }
    };
    let resid = |rs: &[&[c64]], zs: &[Vec<c64>]| -> Vec<Vec<c64>> {
        rs.iter()
            .zip(zs)
            .map(|(r, z)| {
                let mut az = vec![czero(); n];
                a.mul(z, &mut az);
                r.iter().zip(&az).map(|(p, q)| p - q).collect()
            })
            .collect()
    };
    // z = G S⁻¹ Gᵀ r, then the single-precision factor on what is left,
    // then the gradient part once more.
    let pre = |rs: &[&[c64]]| -> Vec<Vec<c64>> {
        let mut zs = vec![vec![czero(); n]; rs.len()];
        coarse(rs, &mut zs);
        let r2 = resid(rs, &zs);
        let mut x = faer::Mat::<c64>::from_fn(n, rs.len(), |r, c| r2[c][r]);
        drop(r2);
        m.solve(&mut x);
        for (c, z) in zs.iter_mut().enumerate() {
            for (r, zr) in z.iter_mut().enumerate() {
                *zr += x[(r, c)];
            }
        }
        drop(x);
        let r3 = resid(rs, &zs);
        let r3r: Vec<&[c64]> = r3.iter().map(|v| &v[..]).collect();
        coarse(&r3r, &mut zs);
        zs
    };
    let bs: Vec<Vec<c64>> = (0..rhs.ncols())
        .map(|c| (0..n).map(|r| rhs[(r, c)] * d[r]).collect())
        .collect();
    let mut ys = start(first, d, bs.len());
    tlog("before gmres");
    // Right-hand sides in batches whose Krylov bases fit in about 400 MB.
    let per = 26.0 * n as f64 * 8.0;
    let batch = ((4.0e8 / per) as usize).clamp(1, bs.len().max(1));
    let mut its = Vec::new();
    for (b, y) in bs.chunks(batch).zip(ys.chunks_mut(batch)) {
        its.extend(gmres(&a, &pre, b, y, gmres_tol(), 300)?);
    }
    tlog("gmres");
    if std::env::var_os("TRACE_FEM_MESH").is_some() {
        eprintln!("  gmres: {its:?} iterations");
    }
    let out = ys
        .into_iter()
        .map(|y| y.iter().zip(d).map(|(v, s)| v * s).collect())
        .collect();
    Ok(out)
}

/// The scaled unknowns to start the iteration from: zero, or `first`.
fn start(mut first: Vec<Vec<c64>>, d: &[f64], cols: usize) -> Vec<Vec<c64>> {
    if first.len() != cols {
        return vec![vec![czero(); d.len()]; cols];
    }
    for x in &mut first {
        x.iter_mut().zip(d).for_each(|(v, s)| *v /= s);
    }
    first
}

/// What one solve leaves for the next on the same mesh.
#[derive(Default)]
struct Kept {
    factor: Option<Precond>,
    past: Past,
}

/// The fields solved so far on this mesh, as an orthonormal basis. The
/// field changes smoothly with frequency, so a few solved points span the
/// ones between them: the best answer in that span is found from a small
/// dense system, and its residual says how good it is.
#[derive(Default)]
struct Past {
    v: Vec<Vec<c64>>,
}

impl Past {
    /// Room for the basis: beyond this the oldest go.
    const BYTES: usize = 300_000_000;

    /// The relative residual (TRACE_FEM_ROM to try others) at which a
    /// prediction is the answer. S hangs on it squared: the projection is
    /// Galerkin's and the matrix symmetric.
    fn tol() -> f64 {
        std::env::var("TRACE_FEM_ROM")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1e-5)
    }

    fn add(&mut self, xs: &[Vec<c64>]) {
        let norm = |v: &[c64]| v.iter().map(|z| z.norm_sqr()).sum::<f64>().sqrt();
        for x in xs {
            let was = norm(x);
            let mut x = x.clone();
            // Twice, or round-off leaves it leaning on the others.
            for _ in 0..2 {
                for v in &self.v {
                    let h: c64 = v.iter().zip(&x).map(|(a, b)| a.conj() * b).sum();
                    x.iter_mut().zip(v).for_each(|(a, b)| *a -= h * b);
                }
            }
            let is = norm(&x);
            if is > 1e-9 * was && is.is_finite() {
                x.iter_mut().for_each(|a| *a /= is);
                let room = (Self::BYTES / (16 * x.len().max(1))).max(2);
                if self.v.len() >= room {
                    self.v.remove(0);
                }
                self.v.push(x);
            }
        }
    }

    /// The best answer in the span for each column of `rhs`, and whether
    /// all of them are good enough to stand. Empty when there is nothing
    /// to go by.
    fn predict(&self, a: &Csr, rhs: &faer::Mat<c64>) -> (Vec<Vec<c64>>, bool) {
        let (n, k) = (a.n(), self.v.len());
        if k == 0 || self.v[0].len() != n {
            return (Vec::new(), false);
        }
        let dot = |u: &[c64], v: &[c64]| -> c64 { u.iter().zip(v).map(|(p, q)| p * q).sum() };
        let mut small = faer::Mat::<c64>::zeros(k, k);
        let mut w = vec![czero(); n];
        for (j, v) in self.v.iter().enumerate() {
            a.mul(v, &mut w);
            for i in 0..k {
                small[(i, j)] = dot(&self.v[i], &w);
            }
        }
        let mut y = faer::Mat::<c64>::from_fn(k, rhs.ncols(), |i, c| {
            (0..n).map(|r| self.v[i][r] * rhs[(r, c)]).sum()
        });
        small.partial_piv_lu().solve_in_place(y.as_mut());
        // Residuals with a unit diagonal, as the solver measures them.
        let scale: Vec<f64> = (0..n)
            .map(|r| {
                let of = |p: &usize| a.col[*p] as usize == r;
                let d = (a.ptr[r]..a.ptr[r + 1])
                    .find(of)
                    .map_or(0.0, |p| a.val[p].norm());
                if d > 1e-300 {
                    1.0 / d.sqrt()
                } else {
                    1.0
                }
            })
            .collect();
        let mut out = Vec::with_capacity(rhs.ncols());
        let mut worst = 0.0f64;
        for c in 0..rhs.ncols() {
            let mut x = vec![czero(); n];
            let mut res: Vec<c64> = (0..n).map(|r| rhs[(r, c)]).collect();
            let sized = |v: &[c64]| {
                let sum: f64 = v.iter().zip(&scale).map(|(z, s)| (z * s).norm_sqr()).sum();
                sum.sqrt()
            };
            let was = sized(&res).max(1e-300);
            for (j, v) in self.v.iter().enumerate() {
                let yj = y[(j, c)];
                x.iter_mut().zip(v).for_each(|(a, b)| *a += yj * b);
            }
            a.mul(&x, &mut w);
            res.iter_mut().zip(&w).for_each(|(a, b)| *a -= b);
            let is = sized(&res) / was;
            // Worse than starting from nothing (or not a number).
            if is.is_nan() || is >= 1.0 {
                return (Vec::new(), false);
            }
            worst = worst.max(is);
            out.push(x);
        }
        if std::env::var_os("TRACE_FEM_MESH").is_some() {
            eprintln!("  from {k} solved fields: residual {worst:.1e}");
        }
        (out, worst < Self::tol())
    }
}

/// The iterative solve with a p-multigrid preconditioner (as Lee, Sun and
/// Cendes's p-type multiplicative Schwarz): Gauss-Seidel on the
/// second-order unknowns, then the first-order (Whitney) block solved by
/// its single-precision factor and the nodal gradient correction, then
/// Gauss-Seidel back. Only the Whitney block is factored, a fifth of the
/// unknowns with first-order fill: a small part of the memory of
/// factoring the whole order-2 matrix (433k unknowns: 9.8 GB).
#[allow(clippy::too_many_arguments)]
fn pmg_solve(
    n: usize,
    trip: Csr,
    rhs: &faer::Mat<c64>,
    grad: &[Vec<(u32, f64)>],
    is_w: &[bool],
    emass: &[[f32; 2]],
    shift: c64,
    f_pre: f64,
    cache: Option<&mut Option<Precond>>,
    first: Vec<Vec<c64>>,
) -> Result<Vec<Vec<c64>>, String> {
    let mut local = None;
    let slot = cache.unwrap_or(&mut local);
    if slot
        .as_ref()
        .is_some_and(|p| p.n != n || (p.f - f_pre).abs() > 1e-9 || !p.pmg)
    {
        *slot = None;
    }
    let tlog = {
        let tm = std::time::Instant::now();
        move |what: &str| {
            if std::env::var_os("TRACE_FEM_TIME").is_some() {
                eprintln!(
                    "  t   {what}: {:.1} s, {} MB",
                    tm.elapsed().as_secs_f64(),
                    rss_mb()
                );
            }
        }
    };
    let mut a = trip;
    // The Whitney unknowns and their place in the block.
    let wl: Vec<u32> = (0..n as u32).filter(|&i| is_w[i as usize]).collect();
    let nw = wl.len();
    let mut loc = vec![u32::MAX; n];
    for (k, &i) in wl.iter().enumerate() {
        loc[i as usize] = k as u32;
    }
    // The W block's entries: (row-local, col-local, index into `a`).
    let sub = |a: &Csr| -> (Vec<usize>, Vec<u32>, Vec<usize>) {
        let mut ptr = Vec::with_capacity(nw + 1);
        ptr.push(0usize);
        let (mut col, mut at) = (Vec::new(), Vec::new());
        for &i in &wl {
            let i = i as usize;
            for k in a.ptr[i]..a.ptr[i + 1] {
                let c = loc[a.col[k] as usize];
                if c != u32::MAX {
                    col.push(c);
                    at.push(k);
                }
            }
            ptr.push(col.len());
        }
        (ptr, col, at)
    };
    let (wptr, wcol, wat) = sub(&a);
    if slot.is_none() {
        let mut diag = vec![0.0f64; n];
        for r in 0..n {
            for k in a.ptr[r]..a.ptr[r + 1] {
                if a.col[k] as usize == r {
                    diag[r] += a.val[k].norm();
                }
            }
        }
        let d: Vec<f64> = diag
            .iter()
            .map(|&v| if v > 1e-300 { 1.0 / v.sqrt() } else { 1.0 })
            .collect();
        let em = |k: usize| {
            emass
                .get(k)
                .map_or(czero(), |m| c64::new(m[0] as f64, m[1] as f64))
        };
        let block = Csr {
            ptr: wptr.clone(),
            col: wcol.clone(),
            val: wat.iter().map(|&k| a.val[k]).collect(),
        };
        let kp = 2.0 * std::f64::consts::PI * f_pre * 1e9 / C0;
        let mut made = None;
        for alpha in [0.0, 0.02, 0.1, 0.5] {
            let sh = shift - c64::new(0.0, alpha * kp * kp);
            let m = factor::<c32>(&block, |q, v| {
                let k = wat[q];
                let (r, c) = (wl[block.row_of(q)] as usize, a.col[k] as usize);
                let v = (v + sh * em(k)) * (d[r] * d[c]);
                // Without ε·mass the loss goes on the scaled diagonal.
                if emass.is_empty() && r == c {
                    v - c64::new(0.0, alpha)
                } else {
                    v
                }
            })?;
            let mut t =
                faer::Mat::<c64>::from_fn(nw, 1, |r, _| c64::new(1.0, (r % 7) as f64 * 0.1));
            m.solve(&mut t);
            if (0..nw).all(|r| t[(r, 0)].re.is_finite() && t[(r, 0)].im.is_finite()) {
                made = Some(m);
                break;
            }
        }
        let m = made.ok_or("the preconditioner's factor broke down (NaN)")?;
        *slot = Some(Precond {
            f: f_pre,
            n,
            d,
            m,
            pmg: true,
        });
    }
    let Some(pc) = slot.as_ref() else {
        return Err("no preconditioner".into());
    };
    let (d, m) = (&pc.d, &pc.m);
    for r in 0..n {
        for k in a.ptr[r]..a.ptr[r + 1] {
            a.val[k] *= d[r] * d[a.col[k] as usize];
        }
    }
    let aw = Csr {
        ptr: wptr,
        col: wcol,
        val: wat.iter().map(|&k| a.val[k]).collect(),
    };
    drop(wat);
    // Nodal gradients in the block's scaled unknowns, and S = Gᵀ Aw G.
    let g: Vec<Vec<(u32, f64)>> = grad
        .iter()
        .map(|c| {
            c.iter()
                .map(|&(e, sg)| (loc[e as usize], sg / d[e as usize]))
                .collect()
        })
        .collect();
    let mut owner: Vec<[(u32, f64); 2]> = vec![[(u32::MAX, 0.0); 2]; nw];
    for (mi, c) in g.iter().enumerate() {
        for &(e, w) in c {
            let o = &mut owner[e as usize];
            let k = if o[0].0 == u32::MAX { 0 } else { 1 };
            o[k] = (mi as u32, w);
        }
    }
    let mut st: Vec<Triplet<usize, usize, c64>> = Vec::new();
    for r in 0..nw {
        for &(mr, wr) in &owner[r] {
            if mr == u32::MAX {
                continue;
            }
            for p in aw.ptr[r]..aw.ptr[r + 1] {
                for &(mc, wc) in &owner[aw.col[p] as usize] {
                    if mc != u32::MAX {
                        st.push(Triplet::new(
                            mr as usize,
                            mc as usize,
                            aw.val[p] * (wr * wc),
                        ));
                    }
                }
            }
        }
    }
    drop(owner);
    let ng = g.len();
    let sf = if ng > 0 {
        Some(factor::<c64>(&Csr::new(ng, st), |_, v| v)?)
    } else {
        None
    };
    tlog("p-multigrid factors");
    let coarse = |rs: &[Vec<c64>], zs: &mut [Vec<c64>]| {
        let Some(sf) = &sf else { return };
        let mut q = faer::Mat::<c64>::from_fn(ng, rs.len(), |mi, c| {
            g[mi].iter().map(|&(e, w)| rs[c][e as usize] * w).sum()
        });
        sf.solve(&mut q);
        for (c, z) in zs.iter_mut().enumerate() {
            for (mi, col) in g.iter().enumerate() {
                let qm = q[(mi, c)];
                for &(e, w) in col {
                    z[e as usize] += qm * w;
                }
            }
        }
    };
    let resid_w = |rs: &[Vec<c64>], zs: &[Vec<c64>]| -> Vec<Vec<c64>> {
        rs.iter()
            .zip(zs)
            .map(|(r, z)| {
                let mut az = vec![czero(); nw];
                aw.mul(z, &mut az);
                r.iter().zip(&az).map(|(p, q)| p - q).collect()
            })
            .collect()
    };
    // The Whitney block: gradients, the factor on what is left, gradients.
    let solve_w = |rs: &[Vec<c64>]| -> Vec<Vec<c64>> {
        let mut zs = vec![vec![czero(); nw]; rs.len()];
        coarse(rs, &mut zs);
        let r2 = resid_w(rs, &zs);
        let mut x = faer::Mat::<c64>::from_fn(nw, rs.len(), |r, c| r2[c][r]);
        drop(r2);
        m.solve(&mut x);
        for (c, z) in zs.iter_mut().enumerate() {
            for (r, zr) in z.iter_mut().enumerate() {
                *zr += x[(r, c)];
            }
        }
        let r3 = resid_w(rs, &zs);
        coarse(&r3, &mut zs);
        zs
    };
    let sm = Smoother::new(&a, is_w, &wl, &loc);
    tlog("smoother");
    // Two sweeps each side: 82 GMRES iterations against 138 with one
    // (patch245 at 433k unknowns).
    // Time in the preconditioner and in its Whitney solve (TRACE_FEM_TIME).
    let (t_pre, t_w) = (
        std::sync::atomic::AtomicU64::new(0),
        std::sync::atomic::AtomicU64::new(0),
    );
    let sweeps: usize = std::env::var("TRACE_FEM_GS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2);
    let pre = |rs: &[&[c64]]| -> Vec<Vec<c64>> {
        let t0 = std::time::Instant::now();
        // All right-hand sides side by side.
        let k = rs.len();
        let pick = |at: &[u32]| -> Vec<c32> {
            let of = |&i: &u32| rs.iter().map(move |r| single(r[i as usize]));
            at.iter().flat_map(of).collect()
        };
        let mut r = pick(&sm.high);
        let mut z = vec![c32::new(0.0, 0.0); r.len()];
        (0..sweeps).for_each(|_| sm.sweep(&r, &mut z, k, false));
        // The residual on the Whitney unknowns, solved there.
        let mut rw = pick(&wl);
        sm.wh.take(&z, &mut rw, k);
        let rw: Vec<Vec<c64>> = (0..k)
            .map(|j| rw.iter().skip(j).step_by(k).map(|&v| double(v)).collect())
            .collect();
        let t1 = std::time::Instant::now();
        let zw = solve_w(&rw);
        t_w.fetch_add(
            t1.elapsed().as_micros() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        let ws: Vec<c32> = (0..nw)
            .flat_map(|i| zw.iter().map(move |w| single(w[i])))
            .collect();
        sm.hw.take(&ws, &mut r, k);
        (0..sweeps).for_each(|_| sm.sweep(&r, &mut z, k, true));
        let zs = (zw.iter().enumerate())
            .map(|(j, w)| {
                let mut out = vec![czero(); n];
                wl.iter().zip(w).for_each(|(&i, v)| out[i as usize] = *v);
                let z = z.iter().skip(j).step_by(k);
                (sm.high.iter().zip(z)).for_each(|(&i, v)| out[i as usize] = double(*v));
                out
            })
            .collect();
        t_pre.fetch_add(
            t0.elapsed().as_micros() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        zs
    };
    let bs: Vec<Vec<c64>> = (0..rhs.ncols())
        .map(|c| (0..n).map(|r| rhs[(r, c)] * d[r]).collect())
        .collect();
    let mut ys = start(first, d, bs.len());
    let per = 26.0 * n as f64 * 8.0;
    let batch = ((4.0e8 / per) as usize).clamp(1, bs.len().max(1));
    let mut its = Vec::new();
    for (b, y) in bs.chunks(batch).zip(ys.chunks_mut(batch)) {
        its.extend(gmres(&a, &pre, b, y, gmres_tol(), 600)?);
    }
    tlog("gmres");
    if std::env::var_os("TRACE_FEM_TIME").is_some() {
        let us = |a: &std::sync::atomic::AtomicU64| {
            a.load(std::sync::atomic::Ordering::Relaxed) as f64 * 1e-6
        };
        eprintln!(
            "  t   in the preconditioner {:.1} s, of it the Whitney solve {:.1} s",
            us(&t_pre),
            us(&t_w)
        );
    }
    if std::env::var_os("TRACE_FEM_MESH").is_some() {
        eprintln!("  gmres (p-multigrid, {nw} of {n} unknowns factored): {its:?} iterations");
    }
    Ok(ys
        .into_iter()
        .map(|y| y.iter().zip(d).map(|(v, s)| v * s).collect())
        .collect())
}

/// Field and curl in tetrahedron `ti` at barycentric point `l`.
fn field_at(
    asm: &Assembled,
    geo: &Geo,
    ti: usize,
    sol: &[c64],
    l: &[f64; 4],
    b: &mut Vec<([f64; 3], [f64; 3])>,
) -> ([c64; 3], [c64; 3]) {
    basis(&geo.g, l, asm.order, b);
    let mut e = [czero(); 3];
    let mut c = [czero(); 3];
    for (k, d) in asm.dof[ti].iter().enumerate() {
        let Some(d) = d else { continue };
        let x = sol[*d as usize];
        for a in 0..3 {
            e[a] += x * b[k].0[a];
            c[a] += x * b[k].1[a];
        }
    }
    (e, c)
}

/// Debug (TRACE_FEM_WHERE): where a pass's marked tetrahedra lie, by
/// region (within 1 mm of a driven sheet's outline, under or over the
/// driven copper, the rest of the dielectric, air near or far), with each
/// region's share of all tetrahedra and of the estimated error.
fn where_report(model: &Model, mesh: &Mesh, asm: &Assembled, eta: &[f64], marked: &[bool]) {
    const NAMES: [&str; 6] = [
        "copper edge <1mm",
        "dielectric under copper",
        "dielectric other",
        "air over copper <3mm",
        "air <10mm of copper",
        "air far",
    ];
    let mm = 1e-3;
    let sheets: Vec<&Sheet> = model
        .sheets
        .iter()
        .filter(|s| s.net != 0 && s.disc.is_none())
        .collect();
    let mut cnt = [[0usize; 2]; 6];
    let mut err = [0.0f64; 6];
    let total: f64 = eta.iter().sum();
    for (ti, s) in asm.tets.iter().enumerate() {
        let p = tet_nodes(mesh, s);
        let c = scale(add(add(p[0], p[1]), add(p[2], p[3])), 0.25);
        let mut edge = f64::MAX;
        let mut over = f64::MAX;
        for sh in &sheets {
            let (u, v) = others(sh.axis);
            let q = [c[u], c[v]];
            let dn = (c[sh.axis] - sh.at).abs();
            let n = sh.poly.len();
            let mut d2 = f64::MAX;
            for k in 0..n {
                d2 = d2.min(crate::fdtd::seg_dist(q, sh.poly[k], sh.poly[(k + 1) % n]));
            }
            edge = edge.min(d2.hypot(dn));
            let inside = point_in_poly(&sh.poly, q, 0.0);
            over = over.min(if inside { dn } else { d2.hypot(dn) });
        }
        let diel = asm.eps[ti].re > 1.01;
        let r = if edge < mm {
            0
        } else if diel {
            if over < 2.0 * mm {
                1
            } else {
                2
            }
        } else if over < 3.0 * mm {
            3
        } else if over < 10.0 * mm {
            4
        } else {
            5
        };
        cnt[r][0] += 1;
        if marked[ti] {
            cnt[r][1] += 1;
        }
        err[r] += eta[ti];
    }
    let nm: usize = cnt.iter().map(|c| c[1]).sum();
    eprintln!("  where: region: tets (share) | marked (share) | error share");
    for r in 0..6 {
        eprintln!(
            "    {:<24} {:>7} ({:>4.1}%) | {:>6} ({:>4.1}%) | {:>4.1}%",
            NAMES[r],
            cnt[r][0],
            100.0 * cnt[r][0] as f64 / asm.tets.len().max(1) as f64,
            cnt[r][1],
            100.0 * cnt[r][1] as f64 / nm.max(1) as f64,
            100.0 * err[r] / total.max(1e-300)
        );
    }
    let mut o: Vec<usize> = (0..eta.len()).collect();
    o.sort_by(|a, b| eta[*b].total_cmp(&eta[*a]));
    for &ti in o.iter().take(12) {
        let p = tet_nodes(mesh, &asm.tets[ti]);
        let c = scale(add(add(p[0], p[1]), add(p[2], p[3])), 0.25);
        let h = p
            .iter()
            .flat_map(|a| p.iter().map(move |b| sub(*a, *b)))
            .map(|d| dot(d, d).sqrt())
            .fold(0.0, f64::max);
        eprintln!(
            "    worst: ({:.2}, {:.2}, {:.2}) mm, size {:.2} mm, er {:.2}, {:.1}% of the error",
            c[0] / mm,
            c[1] / mm,
            c[2] / mm,
            h / mm,
            asm.eps[ti].re,
            100.0 * eta[ti] / total.max(1e-300)
        );
    }
}

/// Per-tetrahedron error indicator from the solutions.
fn estimate(mesh: &Mesh, asm: &Assembled, sols: &[Vec<c64>], f_ghz: f64) -> Vec<f64> {
    let k0 = 2.0 * std::f64::consts::PI * f_ghz * 1e9 / C0;
    let nt = asm.tets.len();
    let mut eta = vec![0.0; nt];
    let geos: Vec<Geo> = asm
        .tets
        .iter()
        .map(|s| tet_geo(tet_nodes(mesh, s)))
        .collect();
    let mut faces: HashMap<[u32; 3], Vec<(usize, [usize; 3])>> = HashMap::new();
    for (ti, s) in asm.tets.iter().enumerate() {
        for (a, b, c) in LOCAL_FACES {
            faces
                .entry([s[a], s[b], s[c]])
                .or_default()
                .push((ti, [a, b, c]));
        }
    }
    let keep_sheet = std::env::var_os("TRACE_FEM_SHEETJUMP").is_some();
    let mut b = Vec::new();
    for sol in sols {
        for ti in 0..nt {
            let (e, _) = field_at(asm, &geos[ti], ti, sol, &[0.25; 4], &mut b);
            let h2 = geos[ti].vol.powf(2.0 / 3.0);
            // The residual curl curl E - k0² εr E. Whitney fields have no
            // curl curl; second-order ones do: their curl is linear in the
            // tetrahedron, c = Σ c_i λ_i, so curl c = Σ ∇λ_i × c_i,
            // constant. Left out, the estimator weighed |k0² εr E| alone
            // and the passes on a patch never settled (dS 0.2 pass after
            // pass).
            let mut cc = [czero(); 3];
            if asm.order >= 2 {
                for i in 0..4 {
                    let mut l = [0.0; 4];
                    l[i] = 1.0;
                    let (_, c) = field_at(asm, &geos[ti], ti, sol, &l, &mut b);
                    let g = geos[ti].g[i];
                    cc[0] += c[2] * g[1] - c[1] * g[2];
                    cc[1] += c[0] * g[2] - c[2] * g[0];
                    cc[2] += c[1] * g[0] - c[0] * g[1];
                }
            }
            let r: f64 = (0..3)
                .map(|a| (cc[a] - e[a] * asm.eps[ti] * (k0 * k0)).norm_sqr())
                .sum();
            eta[ti] += h2 * geos[ti].vol * r;
        }
        for (f, ts) in &faces {
            if ts.len() != 2 {
                continue;
            }
            // A face on a conductor sheet (its edges all PEC): the jumps
            // there are the sheet's surface current and charge, not error.
            // Counted, they marked the whole patch and its ground evenly
            // (TRACE_FEM_SHEETJUMP=1 keeps them, for comparison).
            if !keep_sheet {
                let (t0, loc) = ts[0];
                let on_pec = TRI_EDGES.iter().all(|&(p, q)| {
                    let (x, y) = (loc[p].min(loc[q]), loc[p].max(loc[q]));
                    let k = LOCAL_EDGES.iter().position(|&e| e == (x, y)).unwrap();
                    asm.dof[t0][k].is_none()
                });
                if on_pec {
                    continue;
                }
            }
            let (n, area, _) = tri_geo(face_nodes(mesh, f));
            let mut jump_n = czero();
            let mut cs = Vec::new();
            for (side, (ti, loc)) in ts.iter().enumerate() {
                let mut l = [0.0; 4];
                for k in loc {
                    l[*k] = 1.0 / 3.0;
                }
                let (e, c) = field_at(asm, &geos[*ti], *ti, sol, &l, &mut b);
                let sign = if side == 0 { 1.0 } else { -1.0 };
                jump_n += (e[0] * n[0] + e[1] * n[1] + e[2] * n[2]) * asm.eps[*ti] * sign;
                cs.push(c);
            }
            let d = [
                cs[0][0] - cs[1][0],
                cs[0][1] - cs[1][1],
                cs[0][2] - cs[1][2],
            ];
            let nx = [
                d[1] * n[2] - d[2] * n[1],
                d[2] * n[0] - d[0] * n[2],
                d[0] * n[1] - d[1] * n[0],
            ];
            let jump_t: f64 = nx.iter().map(|v| v.norm_sqr()).sum();
            let v = area.sqrt() * area * (jump_t + k0 * k0 * jump_n.norm_sqr()) * 0.5;
            eta[ts[0].0] += v;
            eta[ts[1].0] += v;
        }
    }
    // A PML's field is meant to die away, not to be resolved: its residual
    // (the stretched equation, not this one) is no error to refine for.
    for (ti, e) in eta.iter_mut().enumerate() {
        if asm.pml[ti] {
            *e = 0.0;
        }
    }
    eta
}

/// The fields the estimator weighs: with parts' loads, each kept port's
/// excitation with the parts in place (its own field plus the waves the
/// loads send back into their ports, Γ (I - S_tt Γ)⁻¹ S_te), so the
/// passes refine where the result's field is, not about each part's own
/// port (four 0-ohm jumpers took most of the DAC cut-out's room). `s` is
/// the S the solutions belong to (each port on its own Z0).
fn loaded_fields(sols: &[Vec<c64>], s: &[c64], z0: &[f64], setup: &Setup) -> Vec<Vec<c64>> {
    let n = sols.len();
    if setup.loads.is_empty() || s.len() != n * n || z0.len() != n {
        return sols.to_vec();
    }
    let zr = setup.z_ref;
    // Γ on each port's own Z0.
    let ld: Vec<(usize, c64)> = setup
        .loads
        .iter()
        .filter(|l| l.0 < n)
        .map(|&(k, g)| match zr {
            Some(r) if (r - z0[k]).abs() > 1e-9 => {
                let one = c64::new(1.0, 0.0);
                let z = (one + g) * r / (one - g);
                if !z.re.is_finite() || !z.im.is_finite() {
                    (k, one)
                } else {
                    (k, (z - z0[k]) / (z + z0[k]))
                }
            }
            _ => (k, g),
        })
        .collect();
    let ti: Vec<usize> = ld.iter().map(|l| l.0).collect();
    let nt = ti.len();
    let mut m = vec![czero(); nt * nt];
    for a in 0..nt {
        for b in 0..nt {
            m[a * nt + b] =
                if a == b { c64::new(1.0, 0.0) } else { czero() } - s[ti[a] * n + ti[b]] * ld[b].1;
        }
    }
    let mi = cinv(&m, nt);
    (0..n)
        .filter(|e| !ti.contains(e))
        .map(|e| {
            let mut f = sols[e].clone();
            for a in 0..nt {
                // Wave into part port a: Γ_a Σ_b M⁻¹_ab S_b,e.
                let mut w = czero();
                for b in 0..nt {
                    w += mi[a * nt + b] * s[ti[b] * n + e];
                }
                let w = w * ld[a].1;
                for (x, y) in f.iter_mut().zip(&sols[ti[a]]) {
                    *x += w * y;
                }
            }
            f
        })
        .collect()
}

fn max_delta(a: &[c64], b: &[c64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| (*x - *y).norm())
        .fold(0.0, f64::max)
}

/// Renormalise S from each port's own Z0 to `z`.
pub fn renormalise(s: &[c64], z0: &[f64], z: f64) -> Vec<c64> {
    let n = z0.len();
    let id = |i: usize, j: usize| if i == j { c64::new(1.0, 0.0) } else { czero() };
    // Z = D (I - S)^-1 (I + S) D
    let ims: Vec<c64> = (0..n * n).map(|k| id(k / n, k % n) - s[k]).collect();
    let ips: Vec<c64> = (0..n * n).map(|k| id(k / n, k % n) + s[k]).collect();
    let inv = cinv(&ims, n);
    let mut zm = matmul(&inv, &ips, n);
    for i in 0..n {
        for j in 0..n {
            zm[i * n + j] *= (z0[i] * z0[j]).sqrt();
        }
    }
    let zm_m: Vec<c64> = (0..n * n).map(|k| zm[k] - id(k / n, k % n) * z).collect();
    let zm_p: Vec<c64> = (0..n * n).map(|k| zm[k] + id(k / n, k % n) * z).collect();
    matmul(&zm_m, &cinv(&zm_p, n), n)
}

fn matmul(a: &[c64], b: &[c64], n: usize) -> Vec<c64> {
    let mut o = vec![czero(); n * n];
    for i in 0..n {
        for j in 0..n {
            for k in 0..n {
                o[i * n + j] += a[i * n + k] * b[k * n + j];
            }
        }
    }
    o
}

fn cinv(a: &[c64], n: usize) -> Vec<c64> {
    let mut m = a.to_vec();
    let mut inv: Vec<c64> = (0..n * n)
        .map(|k| {
            if k / n == k % n {
                c64::new(1.0, 0.0)
            } else {
                czero()
            }
        })
        .collect();
    for c in 0..n {
        let p = (c..n)
            .max_by(|&x, &y| {
                m[x * n + c]
                    .norm()
                    .partial_cmp(&m[y * n + c].norm())
                    .unwrap()
            })
            .unwrap();
        for k in 0..n {
            m.swap(c * n + k, p * n + k);
            inv.swap(c * n + k, p * n + k);
        }
        let d = m[c * n + c];
        for k in 0..n {
            m[c * n + k] /= d;
            inv[c * n + k] /= d;
        }
        for r in 0..n {
            if r != c {
                let f = m[r * n + c];
                for k in 0..n {
                    let (mv, iv) = (m[c * n + k], inv[c * n + k]);
                    m[r * n + k] -= f * mv;
                    inv[r * n + k] -= f * iv;
                }
            }
        }
    }
    inv
}

/// Adaptive solve, then the sweep. `progress` gets a line per step and
/// returns false to stop.
pub fn solve(
    model: &Model,
    setup: &Setup,
    mut progress: impl FnMut(&str) -> bool,
) -> Result<Solution, String> {
    // Second-order elements start from a coarser mesh, as HFSS does.
    // Start at no more than a third of the unknowns allowed, so at least
    // two refinements fit (about 5.5 unknowns per tetrahedron at order 2,
    // 1.2 at order 1).
    let per_tet = if setup.order >= 2 { 5.5 } else { 1.2 };
    let max_tets = ((setup.max_unknowns as f64 / 3.0) / per_tet) as usize;
    let mut mesh = if let Some(m) = &setup.start {
        m.clone()
    } else if setup.order >= 2 {
        model.mesh(setup.f_adapt, setup.per_lambda / 2.0, 5.0, max_tets)
    } else {
        model.mesh(setup.f_adapt, setup.per_lambda, 12.0, max_tets)
    };
    model.snap_round(&mut mesh);
    model.facet_round(&mut mesh, 2 * max_tets);
    // Metal a lumped port drives, thinner than the start mesh (a 0.5 mm
    // dipole rod in a coarse start: no tetrahedron inside it, the port
    // saw an open, S11 0 dB everywhere): refine about it first.
    // (Not a start mesh the model made itself: its cells are the leads'.)
    let mut thin_left = false;
    for _ in 0..if setup.start.is_some() { 0 } else { 16 } {
        let marked = model.thin_driven_metal(&mesh);
        thin_left = marked.iter().any(|&m| m);
        if !thin_left || mesh.tets.len() > 2 * max_tets {
            break;
        }
        mesh.refine(&marked, &[]);
        model.snap_round(&mut mesh);
    }
    // Still too coarse for it at order 2 (a dipole's rods at 100k
    // unknowns: S11 0 dB): first-order elements give about five times the
    // tetrahedra for the same unknowns, so solve at order 1 instead.
    if thin_left && setup.order >= 2 && std::env::var_os("TRACE_FEM_KEEP_ORDER").is_none() {
        if !progress(
            "the driven metal is too thin for second-order elements in these unknowns: \
             solving with first-order elements (finer mesh) instead",
        ) {
            return Err("stopped".into());
        }
        let first = Setup {
            order: 1,
            ..setup.clone()
        };
        return solve(model, &first, progress);
    }
    // Posts and vias thinner than the cells fall out of the mesh whole, and
    // every pass then settles nicely on a model without them (a waveguide
    // filter read as an empty guide, dS 0.001): refine about those.
    // The start mesh alone can be past its third (fine copper edges): leaving
    // vias out is worse than fewer passes, so these may take most of the
    // unknowns allowed. At a third, 6 of the 14 ground vias of half a
    // launch stayed out however many unknowns were given.
    // (A start mesh past the limit from the outset still gets half as much
    // again: a 24-layer board's via had lost its barrel, S11 0 dB.)
    let most = ((setup.max_unknowns as f64 * 0.8 / per_tet) as usize)
        .max(3 * max_tets / 2)
        .max(3 * mesh.tets.len() / 2);
    let mut missed = model.missed_metal(&mesh, &(0..model.solids.len()).collect::<Vec<_>>());
    for _ in 0..16 {
        if missed.is_empty() || mesh.tets.len() > most {
            break;
        }
        let marked = model.over_metal(&mesh, &missed);
        if !marked.contains(&true) {
            break;
        }
        mesh.refine(&marked, &[]);
        model.snap_round(&mut mesh);
        missed = model.missed_metal(&mesh, &missed);
    }
    if !missed.is_empty()
        && !progress(&format!(
            "{} pieces of metal are too small for this mesh and left out: allow more unknowns",
            missed.len()
        ))
    {
        return Err("stopped".into());
    }
    // One sheet from a lumped port on is one piece of copper: in the mesh
    // too. (A line that narrows by 0.05 mm: the coarse mesh's nodes stood
    // on the wider part's edges only, the rest was no copper at all, and
    // the passes settled on the stub that was left, S11 -0.1 dB.)
    let mut torn = model.torn_copper(&mesh);
    let any = |t: &(Vec<bool>, Vec<(u32, u32)>)| t.0.contains(&true) || !t.1.is_empty();
    for _ in 0..24 {
        if !any(&torn) || mesh.tets.len() > most {
            break;
        }
        mesh.refine_with(&torn.0, &torn.1, true);
        model.snap_round(&mut mesh);
        torn = model.torn_copper(&mesh);
    }
    if any(&torn)
        && !progress(
            "the mesh leaves a lumped port's copper in pieces: the result is wrong; \
             allow more unknowns",
        )
    {
        return Err("stopped".into());
    }
    // The driven copper must be whole before any solve: when the start
    // ran short of room, refine the driven nets' own copper again with
    // the room the unknowns allow (most of it; the passes add little
    // there), then check once more.
    let mut breaks = path_breaks(model, &mesh);
    if !breaks.is_empty() && !mesh.short {
        // Refined in full and still apart: the model's own copper is
        // open there (a stub), not the mesh.
        if !progress(&format!("note: {}", breaks.join("; "))) {
            return Err("stopped".into());
        }
    } else if breaks.is_empty()
        && !progress("copper path check: the driven copper is whole from each port")
    {
        return Err("stopped".into());
    }
    if !breaks.is_empty() && mesh.short {
        let feats = model.features(true);
        let pri0: Vec<&Feature> = feats.iter().filter(|f| f.pri == 0).collect();
        // (Snapping round surfaces may have taken the mesh past that: there
        // must be room to split at all.)
        let most = (setup.max_unknowns as f64 * 0.8 / per_tet) as usize;
        let room = ((setup.max_unknowns as f64 * 0.6) / per_tet) as usize;
        let room = room.max(most.min(mesh.tets.len() * 5 / 4));
        if !progress(&format!(
            "the starting mesh broke the driven copper ({}); refining it again (up to {} tetrahedra)",
            breaks.join("; "),
            room
        )) {
            return Err("stopped".into());
        }
        let log = std::env::var_os("TRACE_FEM_MESH").is_some();
        mesh.short = !mesh.refine_rounds(&pri0, room, log);
        model.snap_round(&mut mesh);
        breaks = path_breaks(model, &mesh);
        if !breaks.is_empty() {
            return Err(format!(
                "the mesh cannot hold the driven copper in {} unknowns ({}): \
                 the result would carry no signal; raise --fem-dof or make the window smaller",
                setup.max_unknowns,
                breaks.join("; ")
            ));
        }
    }
    if mesh.short
        && !progress(&format!(
            "the starting mesh ran out of room ({} tetrahedra) before it reached all of the \
             driven copper: the result may be off; raise the unknowns (--fem-dof) or use --order 1",
            mesh.tets.len()
        ))
    {
        return Err("stopped".into());
    }
    // Coarse port faces first: refine the tetrahedra on any port whose
    // mode on the mesh's own triangles is off the fine 2D solve by more
    // than 2%, so the ports start right (their power and Z0 hang on it).
    // The driven ports' model indices (asm.ports holds only these).
    let driven: Vec<usize> = (0..model.ports.len())
        .filter(|&i| !model.ports[i].passive)
        .collect();
    let runs: Vec<(f64, f64)> = model.ports.iter().map(|p| port_run(model, p)).collect();
    for _ in 0..8 {
        let asm = assemble_mesh(model, &mesh, setup.f_adapt, setup.order)?;
        let marked = vec![false; mesh.tets.len()];
        let mut seeds: Vec<Seed> = Vec::new();
        let mut any = false;
        let mut worst_gap = 0.0f64;
        for (pi, pm) in asm.ports.iter().enumerate().filter(|(_, p)| p.gap > 0.02) {
            let axis = model.ports[driven[pi]].axis;
            let run = runs[driven[pi]];
            any = true;
            worst_gap = worst_gap.max(pm.gap);
            // The third of its triangles where the 2D solve's error is
            // largest (by the traces' edges, where the field crowds), by
            // each one's longest side, so the face really gets finer
            // there: the whole face at once spent the room on open
            // laminate and left the pair's Z0 6% off.
            let mut order: Vec<usize> = (0..pm.tris.len()).collect();
            order.sort_by(|&a, &b| pm.err[b].total_cmp(&pm.err[a]));
            let take = (pm.tris.len() / 3).max(1);
            for &ti in order.iter().take(take) {
                let f = pm.tris[ti].f;
                let mut best = (ekey(f[0], f[1]), -1.0);
                for (a, b) in TRI_EDGES {
                    let e = ekey(f[a], f[b]);
                    let l = mesh.len2(e);
                    if l > best.1 {
                        best = (e, l);
                    }
                }
                seeds.push((best.0, axis, run));
            }
        }
        let per = asm.n as f64 / mesh.tets.len().max(1) as f64;
        if !any {
            break;
        }
        // The same edges all along each port's line, not just on its face.
        let edges = along_axis(&mesh, &seeds, model.tol());
        let before = mesh.clone();
        mesh.refine(&marked, &edges);
        model.snap_round(&mut mesh);
        // Refined along the whole line behind each port, this can take
        // most of a small budget (one adaptive pass left at 300k unknowns
        // of order 2): stop at half of it, so the passes have the rest
        // (at 35% a 40k-unknown microstrip's ports stayed coarse enough to
        // read S11 0.023).
        if mesh.tets.len() as f64 * per > PORT_SHARE * setup.max_unknowns as f64 {
            mesh = before;
            break;
        }
        if !progress(&format!(
            "ports: refined to {} tetrahedra (port Z0 on the mesh off by up to {:.1}%)",
            mesh.tets.len(),
            worst_gap * 100.0
        )) {
            return Err("stopped".into());
        }
    }
    let mut passes: Vec<Pass> = Vec::new();
    let mut last_seen: Option<Vec<c64>> = None;
    let mut converged = false;
    let mut last_unknowns = 0;
    let mut last_z0: Vec<f64> = Vec::new();
    // The iterative solver's factor; the last pass's is the final mesh's,
    // so the sweep starts with it.
    let mut cache = Kept::default();
    // How much the mesh grows per share of tetrahedra marked: measured
    // after each pass (closure and the ports' columns add to the marked
    // ones; 2.3 was assumed throughout, a patch on FR4 measured 7, so 30%
    // marked tripled the mesh and two passes took the whole budget). The
    // first pass still starts from 2.3: a smaller first step left the
    // 40k-unknown microstrip of `microstrip_modal_port_conserves_power`
    // reading S11 0.023.
    // HFSS's passes: the mesh grows by `refine` per pass (30% more
    // tetrahedra), converged when dS stays under the limit two passes in a
    // row (its minimum converged passes). Trace grew 1 + 2.3 `refine` (and
    // 3.2 times on a patch's first pass), so two or three passes filled
    // 520k unknowns at dS 0.1; now four at 0.05. TRACE_FEM_OLDGROW=1 keeps
    // the old sizing.
    let hfss_grow = std::env::var_os("TRACE_FEM_OLDGROW").is_none();
    let mut grow_k = if hfss_grow { 5.0 } else { 2.3f64 };
    let mut ok_run = 0usize;
    let mut coarser: Option<Mesh> = None;
    loop {
        let t0 = std::time::Instant::now();
        cache.past = Past::default();
        let (asm, sols, s) = match solve_at(
            model,
            &mesh,
            setup.f_adapt,
            setup.order,
            setup.iterative,
            Some((setup.f_adapt, &mut cache)),
        ) {
            Ok(x) => x,
            // The single-precision factor could not carry the iteration
            // (a tangled cut-out with lumped ports): solve directly in
            // double precision instead.
            Err(e) if e.starts_with("iterative solver") && setup.iterative != Some(true) => {
                if !progress(&format!("{e}; solving directly (double precision)")) {
                    return Err("stopped".into());
                }
                cache.factor = None;
                solve_at(model, &mesh, setup.f_adapt, setup.order, Some(false), None)?
            }
            // A finer mesh that does not fit after all: the one before did.
            Err(e) if e.starts_with(NO_ROOM) && coarser.is_some() => {
                if !progress(&format!("{e}; staying with the last mesh")) {
                    return Err("stopped".into());
                }
                mesh = coarser.take().ok_or(e)?;
                cache.factor = None;
                give_back();
                break;
            }
            Err(e) => return Err(e),
        };
        last_unknowns = asm.n;
        let z0 = port_infos(model, &asm)
            .iter()
            .map(|p| p.z0)
            .collect::<Vec<f64>>();
        let raw = s.clone();
        // Converge on the S-parameters the user gets (renormalised), and
        // on the ports' Z0 to within 0.5% (HFSS's port accuracy).
        let s = match setup.z_ref {
            Some(z) => renormalise(&s, &z0, z),
            None => s,
        };
        let z_moved = last_z0
            .iter()
            .zip(&z0)
            .any(|(a, b)| (a - b).abs() > 0.005 * b);
        let z_text = z0
            .iter()
            .map(|z| format!("{z:.1}"))
            .collect::<Vec<_>>()
            .join(" / ");
        last_z0 = z0;
        let np = (s.len() as f64).sqrt().round() as usize;
        let seen = terminate(&s, np, &setup.loads);
        let delta = last_seen.as_ref().map(|p| max_delta(p, &seen));
        if std::env::var_os("TRACE_FEM_MESH").is_some() {
            let m = (seen.len() as f64).sqrt().round() as usize;
            let txt: Vec<String> = seen
                .iter()
                .take(m.min(3) * m)
                .map(|z| format!("{:.3}<{:.0}", z.norm(), z.arg().to_degrees()))
                .collect();
            eprintln!("  S seen: {}", txt.join(" "));
        }
        last_seen = Some(seen);
        passes.push(Pass {
            tets: mesh.tets.len(),
            unknowns: asm.n,
            delta_s: delta,
            s: s.clone(),
            seconds: t0.elapsed().as_secs_f64(),
        });
        let line = format!(
            "pass {}: {} tetrahedra, {} unknowns, dS {}, {:.1} s; port Z0 {z_text} ohm",
            passes.len(),
            mesh.tets.len(),
            asm.n,
            delta
                .map(|d| format!("{d:.4}"))
                .unwrap_or_else(|| "-".into()),
            t0.elapsed().as_secs_f64()
        );
        if !progress(&line) {
            return Err("stopped".into());
        }
        if let Some(d) = delta {
            if d < setup.delta_s && !z_moved {
                ok_run += 1;
            } else {
                ok_run = 0;
            }
            let need = if hfss_grow { 2 } else { 1 };
            if ok_run >= need && passes.len() >= setup.min_passes {
                converged = true;
                break;
            }
        }
        // Each pass grows the mesh by about 1 + 2.3 `refine` (1.7 times at
        // the default 0.3, near HFSS's own growth per pass): the share
        // marked is set from the growth measured so far; near the limit
        // fewer, so a last pass fits.
        let room = setup.max_unknowns as f64 / asm.n as f64;
        if passes.len() >= setup.max_passes || room < 1.15 {
            break;
        }
        let grow = if hfss_grow {
            1.0 + setup.refine
        } else {
            1.0 + 2.3 * setup.refine
        }
        .min(0.92 * room);
        let frac = ((grow - 1.0) / grow_k).clamp(0.01, setup.refine.max(0.01));
        let eta = estimate(
            &mesh,
            &asm,
            &loaded_fields(&sols, &raw, &last_z0, setup),
            setup.f_adapt,
        );
        let mut order: Vec<usize> = (0..eta.len()).collect();
        order.sort_by(|a, b| eta[*b].partial_cmp(&eta[*a]).unwrap());
        let mut take = ((eta.len() as f64) * frac).ceil() as usize;
        let mut marked = vec![false; eta.len()];
        let mut edges = Vec::new();
        for &i in order.iter().take(take) {
            marked[i] = true;
        }
        if std::env::var_os("TRACE_FEM_WHERE").is_some() {
            where_report(model, &mesh, &asm, &eta, &marked);
        }
        // Ports: refine their own worst triangles too, as their 2D solve
        // sets the mode and Z0; all along the line behind each port, so the
        // line stays even. Only while a port's mode on the mesh is off the
        // fine 2D solve (by 0.5%, HFSS's port accuracy), and by the pass's
        // own share: at a fixed 30% the ports' columns alone nearly tripled
        // a patch's mesh each pass after its Z0 had settled.
        let mut seeds: Vec<Seed> = Vec::new();
        for (pi, pm) in asm.ports.iter().enumerate().filter(|(_, p)| p.gap > 0.005) {
            let axis = model.ports[driven[pi]].axis;
            let run = runs[driven[pi]];
            let mut o: Vec<usize> = (0..pm.err.len()).collect();
            o.sort_by(|a, b| pm.err[*b].partial_cmp(&pm.err[*a]).unwrap());
            for &i in o.iter().take(((o.len() as f64) * frac).ceil() as usize) {
                if pm.err[i] > 0.0 {
                    // Split the triangle's own longest side, so the port's
                    // 2D mesh really gets finer.
                    let t = pm.tris[i].f;
                    let mut best = (ekey(t[0], t[1]), -1.0);
                    for (a, b) in TRI_EDGES {
                        let e = ekey(t[a], t[b]);
                        let l = mesh.len2(e);
                        if l > best.1 {
                            best = (e, l);
                        }
                    }
                    seeds.push((best.0, axis, run));
                }
            }
        }
        edges.extend(along_axis(&mesh, &seeds, model.tol()));
        // The estimator sees sorted tets in the same order as the mesh.
        let before = mesh.clone();
        let per = asm.n as f64 / before.tets.len().max(1) as f64;
        mesh.refine(&marked, &edges);
        model.snap_round(&mut mesh);
        // Over the limit: refine fewer (the worst half, then a quarter),
        // else stop on the last solved mesh (the sweep uses it).
        let mut fits = mesh.tets.len() as f64 * per <= setup.max_unknowns as f64;
        for _ in 0..3 {
            if fits {
                break;
            }
            take /= 2;
            if take < eta.len() / 50 {
                break;
            }
            mesh = before.clone();
            if setup.fill {
                edges.clear();
            }
            marked.iter_mut().for_each(|m| *m = false);
            for &i in order.iter().take(take) {
                marked[i] = true;
            }
            mesh.refine(&marked, &edges);
            model.snap_round(&mut mesh);
            fits = mesh.tets.len() as f64 * per <= setup.max_unknowns as f64;
        }
        if !fits {
            if std::env::var_os("TRACE_FEM_MESH").is_some() {
                eprintln!(
                    "  pass refinement over the limit: {} -> {} tetrahedra (take {take} of {})",
                    before.tets.len(),
                    mesh.tets.len(),
                    eta.len()
                );
            }
            mesh = before;
            break;
        }
        let q = take as f64 / eta.len().max(1) as f64;
        if q > 0.0 {
            let g = mesh.tets.len() as f64 / before.tets.len().max(1) as f64;
            grow_k = ((g - 1.0) / q).clamp(1.0, 30.0);
        }
        coarser = Some(before);
    }
    let sweep = if setup.sweep.is_empty() {
        vec![setup.f_adapt]
    } else {
        setup.sweep.clone()
    };
    // One single-precision factor serves the sweep points near its
    // frequency (the iterative solver only); the points that share one are
    // solved together, the adaptive frequency's first (the last pass left
    // its factor).
    let mut solved: Vec<(f64, Vec<c64>, Vec<PortInfo>)> = Vec::new();
    // Once a point has failed on another's factor, each has its own: the
    // failures cost more than the factors.
    // And once one has failed on its own, single precision will not do.
    let (mut own, mut sure) = (false, false);
    let mut moved = Vec::new();
    let mut solve_f = |f: f64,
                       solved: &mut Vec<(f64, Vec<c64>, Vec<PortInfo>)>,
                       progress: &mut dyn FnMut(&str) -> bool|
     -> Result<(), String> {
        let at = cache.factor.as_ref().map(|c| c.f).filter(|_| !own);
        let fa = near_anchor(f, setup.f_adapt, at);
        let direct = sure
            .then(|| solve_at(model, &mesh, f, setup.order, Some(false), None).ok())
            .flatten();
        let first = match direct {
            Some(x) => Ok(x),
            None => solve_at(
                model,
                &mesh,
                f,
                setup.order,
                setup.iterative,
                Some((fa, &mut cache)),
            ),
        };
        let (asm, sols, s) = match first {
            Ok(x) => x,
            // A factor from another frequency can fail to precondition
            // a point (the iteration stalls or blows up): factor there.
            Err(e)
                if e.starts_with("iterative solver")
                    && (near_anchor(f, setup.f_adapt, None) - fa).abs() > 1e-9 =>
            {
                let fl = near_anchor(f, setup.f_adapt, None);
                progress(&format!("sweep: {f:.4} GHz: {e}; factoring at {fl:.4} GHz"));
                own = true;
                cache.factor = None;
                solve_at(
                    model,
                    &mesh,
                    f,
                    setup.order,
                    setup.iterative,
                    Some((fl, &mut cache)),
                )
                .or_else(|e| {
                    if e.starts_with("iterative solver") {
                        progress(&format!("sweep: {f:.4} GHz: {e}; solving directly"));
                        (cache.factor, sure) = (None, true);
                        solve_at(model, &mesh, f, setup.order, Some(false), None)
                    } else {
                        Err(e)
                    }
                })?
            }
            // Factored here and still failing: try the older anchor (a
            // factor well above a low point holds), only then directly
            // (double precision: about twice the memory).
            Err(e)
                if e.starts_with("iterative solver")
                    && (anchor(f, setup.f_adapt) - fa).abs() > 1e-9 =>
            {
                let fo = anchor(f, setup.f_adapt);
                progress(&format!(
                    "sweep: {f:.4} GHz: {e}; using the {fo:.3} GHz factor"
                ));
                cache.factor = None;
                solve_at(
                    model,
                    &mesh,
                    f,
                    setup.order,
                    setup.iterative,
                    Some((fo, &mut cache)),
                )
                .or_else(|e| {
                    if e.starts_with("iterative solver") {
                        progress(&format!("sweep: {f:.4} GHz: {e}; solving directly"));
                        (cache.factor, sure) = (None, true);
                        solve_at(model, &mesh, f, setup.order, Some(false), None)
                    } else {
                        Err(e)
                    }
                })?
            }
            Err(e) if e.starts_with("iterative solver") => {
                progress(&format!("sweep: {f:.4} GHz: {e}; solving directly"));
                (cache.factor, sure) = (None, true);
                solve_at(model, &mesh, f, setup.order, Some(false), None)?
            }
            Err(e) => return Err(e),
        };
        if setup.slopes {
            if let Some(v) = node_slopes(&model.at_freq(f), &mesh, &asm, &sols, f) {
                moved.push((f, v));
            }
        }
        // (What a point leaves behind stood in the way of the next one's
        // factor: 1.2 million unknowns ran out of 16 GB at the fifteenth.)
        drop(sols);
        give_back();
        // A passive model cannot give out more power than it takes in. A
        // point that does (a sweep once read 6.7 dB of gain at 0.59 GHz) is
        // solved again directly, in double precision; if it still is not
        // passive, the mesh is too coarse there and the log says so.
        let mut s = s;
        let worst = max_column_power(&s);
        if worst > PASSIVE_TOL && setup.iterative != Some(false) {
            progress(&format!(
                "sweep: {f:.4} GHz: |S|² over a column {worst:.3} (more out than in): solving directly"
            ));
            cache.factor = None;
            s = solve_at(model, &mesh, f, setup.order, Some(false), None)?.2;
        }
        let worst = max_column_power(&s);
        if worst > PASSIVE_TOL {
            progress(&format!(
                "sweep: {f:.4} GHz: |S|² over a column {worst:.3}: not passive; the mesh is likely too coarse at this frequency"
            ));
        }
        let z0 = port_infos(model, &asm)
            .iter()
            .map(|p| p.z0)
            .collect::<Vec<f64>>();
        let s = match setup.z_ref {
            Some(z) => renormalise(&s, &z0, z),
            None => s,
        };
        if std::env::var_os("TRACE_FEM_TIME").is_some() {
            // (To have them, should the rest of a long sweep be lost.)
            let l: Vec<String> = s
                .iter()
                .map(|v| format!("{:.6} {:.6}", v.re, v.im))
                .collect();
            eprintln!("  S {f:.9} {}", l.join(" "));
        }
        solved.push((f, s, port_infos(model, &asm)));
        solved.sort_by(|a, b| a.0.total_cmp(&b.0));
        if !progress(&format!(
            "sweep: {f:.4} GHz solved ({} so far)",
            solved.len()
        )) {
            return Err("stopped".into());
        }
        Ok(())
    };
    let lo = anchor(0.0, setup.f_adapt);
    let (high, low): (Vec<f64>, Vec<f64>) = sweep.iter().partition(|&&f| f >= lo);
    if setup.interp_tol > 0.0 && sweep.len() > 4 {
        // Interpolating sweep: solve the ends of each band, then the middle
        // of the widest gap, until two in a row land within interp_tol of
        // what the solved points predict. (Each band has the whole number
        // of points: once the high one took them all, and the low one of a
        // long coupler was drawn through its two ends.)
        for band in [&high, &low] {
            if band.is_empty() {
                continue;
            }
            let (f0, f1) = band
                .iter()
                .fold((f64::MAX, f64::MIN), |(a, b), &f| (a.min(f), b.max(f)));
            let mut pts = vec![f1, f0, 0.5 * (f0 + f1)];
            pts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
            for f in pts {
                solve_f(f, &mut solved, &mut progress)?;
            }
            let mut good = 0;
            let mut miss = 0.0;
            let mut last_f = 0.5 * (f0 + f1);
            // Few enough points asked to solve them all: half as many spent
            // without a curve that holds, and they are.
            let few = band.len() <= setup.interp_max;
            let most = if few {
                (band.len() / 2).max(INTERP_MIN)
            } else {
                setup.interp_max
            };
            while (good < 2 || band_points(&solved, f0, f1) < INTERP_MIN)
                && band_points(&solved, f0, f1) < most
            {
                let inb: Vec<f64> = solved
                    .iter()
                    .map(|p| p.0)
                    .filter(|&f| f >= f0 - 1e-9 && f <= f1 + 1e-9)
                    .collect();
                let Some(widest) = inb
                    .windows(2)
                    .map(|w| w[1] - w[0])
                    .max_by(|x, y| x.total_cmp(y))
                else {
                    break;
                };
                // Of the gaps nearly as wide as the widest, the one nearest
                // the last point solved: its factor serves it.
                let Some((ga, gb)) = inb
                    .windows(2)
                    .map(|w| (w[0], w[1]))
                    .filter(|w| w.1 - w.0 >= 0.7 * widest)
                    .min_by(|x, y| {
                        let d = |w: &(f64, f64)| (0.5 * (w.0 + w.1) / last_f).ln().abs();
                        d(x).total_cmp(&d(y))
                    })
                else {
                    break;
                };
                let f = 0.5 * (ga + gb);
                last_f = f;
                let guess = Interp::new(&solved).at(f);
                // (One that will not solve does not cost those that did.)
                match solve_f(f, &mut solved, &mut progress) {
                    Err(e) if e != "stopped" => {
                        progress(&format!(
                            "sweep: {f:.4} GHz would not solve ({e}): the curve is drawn through the {} points before it",
                            solved.len()
                        ));
                        miss = f64::INFINITY;
                        break;
                    }
                    r => r?,
                }
                let got = &solved.iter().find(|p| (p.0 - f).abs() < 1e-12).unwrap().1;
                let err = guess
                    .iter()
                    .zip(got)
                    .map(|(a, b)| (a - b).norm())
                    .fold(0.0, f64::max);
                good = if err < setup.interp_tol { good + 1 } else { 0 };
                miss = err;
            }
            // (A horn with narrow spikes: VSWR 7.4 drawn at 4.61 GHz between
            // two solved points, 1.4 solved there.)
            if few && good < 2 && miss > setup.interp_tol && miss.is_finite() {
                progress(
                    "sweep: no smooth curve through the solved points: solving each one asked",
                );
                for &f in band.iter().rev() {
                    if solved.iter().any(|p| (p.0 - f).abs() < 1e-9) {
                        continue;
                    }
                    match solve_f(f, &mut solved, &mut progress) {
                        Err(e) if e != "stopped" => {
                            progress(&format!("sweep: {f:.4} GHz would not solve ({e})"));
                            break;
                        }
                        r => r?,
                    }
                }
                continue;
            }
            // Out of points, not out of error: say so.
            if good < 2 && miss > setup.interp_tol && miss.is_finite() {
                progress(&format!(
                    "sweep: {f0:.4} to {f1:.4} GHz is still up to {:.0} dB off between its {} solved points: solve more of them",
                    20.0 * miss.log10(),
                    band_points(&solved, f0, f1)
                ));
            }
        }
    } else {
        // One point that will not solve does not cost the others: left out
        // (`Solution::solved` has those solved), as long as most were.
        let mut lost = 0;
        for f in high.iter().rev().chain(low.iter().rev()) {
            match solve_f(*f, &mut solved, &mut progress) {
                Err(e) if e != "stopped" && 2 * (lost + 1) < solved.len() => {
                    lost += 1;
                    progress(&format!("sweep: {f:.4} GHz left out: {e}"));
                }
                r => r?,
            }
        }
    }
    // An interpolated point between two solved ones can overshoot into
    // more power out than in (a return loss below 0 dB on a passive
    // model): the solved points are checked, the interpolated ones were
    // not. Solve each such point (the worst first) and look again, up to
    // a dozen times.
    if setup.interp_tol > 0.0 {
        for _ in 0..12 {
            let curve = Interp::new(&solved);
            let bad = sweep
                .iter()
                .filter(|&&f| !solved.iter().any(|p| (p.0 - f).abs() < 1e-9))
                .map(|&f| (f, max_column_power(&curve.at(f))))
                .filter(|&(_, w)| w > PASSIVE_TOL)
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let Some((f, w)) = bad else { break };
            progress(&format!(
                "sweep: {f:.4} GHz interpolated to |S|² {w:.3} over a column (more out than in): solving it"
            ));
            solve_f(f, &mut solved, &mut progress)?;
        }
    }
    let slopes = setup.slopes.then(|| {
        moved.sort_by(|a: &(f64, _), b| a.0.total_cmp(&b.0));
        Slopes {
            nodes: mesh.nodes.clone(),
            tets: mesh.tets.clone(),
            at: std::mem::take(&mut moved),
        }
    });
    let curve = Interp::new(&solved);
    let out_s: Vec<Vec<c64>> = sweep.iter().map(|&f| curve.at(f)).collect();
    let info: Vec<Vec<PortInfo>> = sweep.iter().map(|&f| interp_info(&solved, f)).collect();
    let solved_f: Vec<f64> = solved.iter().map(|p| p.0).collect();
    let names: Vec<String> = model
        .ports
        .iter()
        .filter(|p| !p.passive)
        .map(|p| p.name.clone())
        .chain(model.lumped.iter().map(|l| l.name.clone()))
        .collect();
    let mut embedded = Vec::new();
    let mut map = None;
    let fields = match &setup.fields {
        Some(ask) => {
            progress(&format!("fields at {:.3} GHz for the 3D view", ask.f_ghz));
            let fa = anchor(ask.f_ghz, setup.f_adapt);
            let (asm, sols, _) = match solve_at(
                model,
                &mesh,
                ask.f_ghz,
                setup.order,
                setup.iterative,
                Some((fa, &mut cache)),
            ) {
                Ok(x) => x,
                Err(e) if e.starts_with("iterative solver") => {
                    solve_at(model, &mesh, ask.f_ghz, setup.order, Some(false), None)?
                }
                Err(e) => return Err(e),
            };
            if let Some(step) = ask.each {
                for (p, sol) in sols.iter().enumerate() {
                    progress(&format!("far field of port {} of {}", p + 1, sols.len()));
                    let name = names.get(p).cloned().unwrap_or_default();
                    let g = field_grid(model, &mesh, &asm, sol, ask, name);
                    embedded.push(crate::farfield::compute(model, &g, None, step)?);
                }
            }
            // The power each port's unit wave carries in (`solve_at`).
            let watts = |pe: usize| -> f64 {
                let np = asm.ports.len();
                if pe < np {
                    asm.ports[pe].norm.powi(2) / 2.0
                } else {
                    model.lumped[pe - np].r / 8.0
                }
            };
            let both = (0..6)
                .filter(|&f| model.walls[f] == Wall::Magnetic)
                .fold(1.0, |k, _| k * 2.0);
            if ask.weights.is_empty() {
                let p = ask.port.min(sols.len().saturating_sub(1));
                if let (Some(sol), false) = (sols.get(p), ask.planes.is_empty()) {
                    map = Some(plane_map(model, &mesh, &asm, sol, ask, watts(p)));
                }
                sols.get(p).map(|sol| FieldGrid {
                    sheets: sheet_currents(model, &mesh, &asm, sol, ask),
                    watts: watts(p) * both,
                    ..field_grid(
                        model,
                        &mesh,
                        &asm,
                        sol,
                        ask,
                        names.get(p).cloned().unwrap_or_default(),
                    )
                })
            } else {
                // The problem is linear: the field of all ports driven
                // is the weighted sum of each port's own.
                let len = sols.first().map_or(0, |s| s.len());
                let mut sum = vec![czero(); len];
                for (sol, w) in sols.iter().zip(&ask.weights) {
                    for (a, b) in sum.iter_mut().zip(sol.iter()) {
                        *a += *w * *b;
                    }
                }
                let p: f64 = (ask.weights.iter().enumerate())
                    .take(sols.len())
                    .map(|(k, w)| w.norm_sqr() * watts(k))
                    .sum();
                if len > 0 && !ask.planes.is_empty() {
                    map = Some(plane_map(model, &mesh, &asm, &sum, ask, p));
                }
                (len > 0).then(|| FieldGrid {
                    sheets: sheet_currents(model, &mesh, &asm, &sum, ask),
                    watts: p * both,
                    ..field_grid(model, &mesh, &asm, &sum, ask, "array".into())
                })
            }
        }
        None => None,
    };
    Ok(Solution {
        ports: model
            .ports
            .iter()
            .filter(|p| !p.passive)
            .map(|p| p.name.clone())
            .chain(model.lumped.iter().map(|l| l.name.clone()))
            .collect(),
        passes,
        converged,
        missed: missed.len(),
        f: sweep,
        s: out_s,
        info,
        solved: solved_f,
        z_ref: setup.z_ref,
        tets: mesh.tets.len(),
        unknowns: last_unknowns,
        fields,
        map,
        embedded,
        slopes,
    })
}

// ---------------------------------------------------------------- models

const MM: f64 = 1e-3;
const MIL: f64 = 25.4e-6;

/// An air-filled rectangular waveguide `a` x `b` (mm), `len` long (mm),
/// optionally with a dielectric slab of `er` filling `slab` mm in the middle.
pub fn waveguide(a: f64, b: f64, len: f64, slab: Option<(f64, f64)>) -> Model {
    let mut solids = Vec::new();
    if let Some((er, l)) = slab {
        let z0 = (len - l) / 2.0;
        solids.push(Solid {
            shape: Shape::Box {
                lo: [0.0, 0.0, z0 * MM],
                hi: [a * MM, b * MM, (z0 + l) * MM],
            },
            fill: Fill::Dielectric { er, tand: 0.0 },
        });
    }
    let port = |name: &str, high: bool| Port {
        name: name.into(),
        axis: 2,
        high,
        lo: [0.0, 0.0],
        hi: [a * MM, b * MM],
        mode: Mode::Te10,
        deembed: 0.0,
        passive: false,
    };
    Model {
        spec_ghz: None,
        lo: [0.0; 3],
        hi: [a * MM, b * MM, len * MM],
        walls: [Wall::Pec; 6],
        er: 1.0,
        solids,
        sheets: Vec::new(),
        ports: vec![port("P1", false), port("P2", true)],
        copper: None,
        lumped: Vec::new(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineKind {
    Microstrip,
    Stripline,
    /// Coplanar waveguide: grounds beside the strip, no plane under it.
    Cpw,
    /// Grounded coplanar: grounds beside the strip and a plane under it.
    Cpwg,
}

/// A straight line `len` mil long: width `w`, dielectric `h` (microstrip,
/// CPW, CPWG: substrate height; stripline: the full plane-to-plane spacing
/// with the strip in the middle), all in mil. The strip is a zero-thickness
/// sheet. Microstrip has air above to 5h with a PEC lid (as a wave port
/// needs a closed outline) and radiation side walls are not used: the box
/// is shielded, wide enough (w + 10h) that the walls barely touch the field.
pub fn line(kind: LineKind, w: f64, h: f64, er: f64, tand: f64, len: f64) -> Model {
    line_spec(&LineSpec {
        kind,
        w,
        h,
        er,
        tand,
        len,
        gap: 0.0,
        pair: None,
    })
}

/// A line's cross-section, mil (see `line`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineSpec {
    pub kind: LineKind,
    pub w: f64,
    pub h: f64,
    pub er: f64,
    pub tand: f64,
    pub len: f64,
    /// CPW/CPWG: the gap from each strip to the coplanar ground.
    pub gap: f64,
    /// An edge-coupled pair at this spacing (edge to edge): the ports then
    /// take the odd mode and Z0 is the differential impedance.
    pub pair: Option<f64>,
}

/// The line of `spec`: single or a pair, any kind. Coplanar grounds run
/// out to the side walls (perfect conductor, which stand in for the via
/// fence joining a CPWG's grounds to its plane).
pub fn line_spec(spec: &LineSpec) -> Model {
    let LineSpec {
        kind,
        w,
        h,
        er,
        tand,
        len,
        gap,
        pair,
    } = *spec;
    let coplanar = matches!(kind, LineKind::Cpw | LineKind::Cpwg);
    let span = match pair {
        Some(s) => 2.0 * w + s,
        None => w,
    };
    // Coplanar ground width: past where the field has died.
    let gw = if coplanar {
        (2.0 * (span + 2.0 * gap)).max(3.0 * h)
    } else {
        0.0
    };
    let width = if coplanar {
        span + 2.0 * gap + 2.0 * gw
    } else {
        span + 10.0 * h
    };
    // Air under a CPW (no plane there), and over any outer line.
    let air = if coplanar {
        (5.0 * h).max(4.0 * (span + 2.0 * gap))
    } else {
        // (HFSS takes a port's edges for metal: over a wide line a low lid
        // is felt, 17 ohm at 5 h read 15.9.)
        (5.0 * h).max(2.0 * span)
    };
    let sub0 = if kind == LineKind::Cpw { air } else { 0.0 };
    let (top, strip_z) = match kind {
        LineKind::Stripline => (h, h / 2.0),
        _ => (sub0 + h + air, sub0 + h),
    };
    let x0 = (width - span) / 2.0;
    let box_ = |z0: f64, z1: f64, er: f64, tand: f64| Solid {
        shape: Shape::Box {
            lo: [0.0, 0.0, z0 * MIL],
            hi: [width * MIL, len * MIL, z1 * MIL],
        },
        fill: Fill::Dielectric { er, tand },
    };
    let mut solids = vec![box_(sub0, sub0 + h, er, tand)];
    if kind != LineKind::Stripline {
        solids.push(box_(sub0 + h, top, 1.0, 0.0));
    }
    if kind == LineKind::Cpw {
        solids.push(box_(0.0, sub0, 1.0, 0.0));
    }
    let strip = |xa: f64, xb: f64, net: u32| Sheet {
        axis: 2,
        at: strip_z * MIL,
        poly: vec![
            [xa * MIL, 0.0],
            [xb * MIL, 0.0],
            [xb * MIL, len * MIL],
            [xa * MIL, len * MIL],
        ],
        holes: Vec::new(),
        disc: None,
        net,
    };
    let mut sheets = match pair {
        Some(s) => vec![strip(x0, x0 + w, 1), strip(x0 + w + s, x0 + span, 2)],
        None => vec![strip(x0, x0 + w, 1)],
    };
    if coplanar {
        sheets.push(strip(0.0, x0 - gap, 0));
        sheets.push(strip(x0 + span + gap, width, 0));
    }
    let mode = if pair.is_some() {
        Mode::Diff { plus: 1, minus: 2 }
    } else {
        Mode::Tem { signal: 1 }
    };
    let port = |name: &str, high: bool| Port {
        name: name.into(),
        axis: 1,
        high,
        lo: [0.0, 0.0],
        hi: [width * MIL, top * MIL],
        mode,
        deembed: 0.0,
        passive: false,
    };
    Model {
        spec_ghz: None,
        lo: [0.0; 3],
        hi: [width * MIL, len * MIL, top * MIL],
        walls: [Wall::Pec; 6],
        er: 1.0,
        solids,
        sheets,
        ports: vec![port("P1", false), port("P2", true)],
        copper: None,
        lumped: Vec::new(),
    }
}

/// A via transition from the stack-up, the same geometry the FDTD solver
/// and openEMS get: planes with round antipads, pads, the barrel (and its
/// stub), return vias, and the two traces running out to wave ports at
/// either end, with the reference planes moved back to the via. Copper is
/// perfect conductor; side walls radiate (the board goes on).
pub fn via(stackup: &crate::Stackup, setup: &crate::fdtd::ViaSetup) -> Result<Model, String> {
    via_near(stackup, setup, None)
}

/// The same with a second via or pair beside it (`viafield`): ports 1 and 2
/// the first one's ends, 3 and 4 its neighbour's.
pub fn via_near(
    stackup: &crate::Stackup,
    setup: &crate::fdtd::ViaSetup,
    near: Option<&crate::viafield::Near>,
) -> Result<Model, String> {
    let stackup = crate::fdtd::materials(stackup, setup.er, setup.df);
    let m = crate::fdtd::model(&stackup, setup)?;
    let mut site = crate::viafield::sited(&m, near)?;
    let away = near.map_or([0.0; 2], |n| [n.along * MIL, n.away * MIL]);
    let z = |l: usize| -m.st.sheet[l] * MIL;
    let nl = m.nl;
    let h_max = m.st.slabs.iter().map(|s| s.1 - s.0).fold(0.0, f64::max);
    let reach = m.w[0].max(m.w[1]) / 2.0 + 5.0 * h_max;
    let half_w = (2.5 * m.ra).max(setup.return_dist + 2.0 * m.rp).max(reach) * MIL;
    // Wave ports need only clear the via's fringing field (they take the
    // line's own mode), so they sit closer than the FDTD's sources do;
    // a shorter box is a much smaller mesh.
    let xa = m.port_at.min(m.ra.max(m.rp) + reach + 2.0 * h_max) * MIL;
    // Air beyond an outer copper that is not a plane (a trace or a pad
    // sits there, and a wall on it would short them).
    // (And where the barrel comes out through an outer plane: the box's
    // wall on it would join them, a stub to ground.)
    let outer = |l: usize| !m.planes[l] || !m.thru && (l == m.via_top || l == m.via_bot);
    // The ground vias where the board has them; one on a trace's way out is
    // not there (the traces here may leave otherwise than on the board).
    if near.is_none() && !setup.grounds.is_empty() {
        let w = m.w[0].max(m.w[1]) / 2.0 + m.rd + 2.0;
        site.ground = (setup.grounds.iter().copied())
            .filter(|g| {
                g[0].abs() < xa / MIL - 2.0 * m.rd && g[1].abs() < half_w / MIL - 2.0 * m.rd
            })
            .filter(|g| {
                (site.signal.iter()).all(|s| {
                    (g[1] - s[1]).abs() > w && (g[0] - s[0]).hypot(g[1] - s[1]) > m.ra + m.rd + 1.0
                        || g[0].abs() < 1e-6 && (g[1] - s[1]).abs() > m.ra + m.rd + 1.0
                })
            })
            .collect();
    }
    let air_top = if outer(0) {
        5.0 * (m.st.slabs[0].1 - m.st.slabs[0].0) * MIL
    } else {
        0.0
    };
    let last = m.st.slabs.len() - 1;
    let air_bot = if outer(nl - 1) {
        5.0 * (m.st.slabs[last].1 - m.st.slabs[last].0) * MIL
    } else {
        0.0
    };
    let lo = [-xa + away[0].min(0.0), -half_w, z(nl - 1) - air_bot];
    let hi = [xa + away[0].max(0.0), away[1] + half_w, z(0) + air_top];
    let mut solids = Vec::new();
    // The top slab holds the top copper's thickness too (the stack-up's
    // convention); beside a top trace that is air, not laminate.
    let t_top = if !m.planes[0] {
        stackup
            .copper_layers()
            .next()
            .map(|c| c.thickness.mil())
            .unwrap_or(0.0)
    } else {
        0.0
    };
    // A plane is one sheet at its copper's top face; when the nearest
    // signal layer is below it, the field sees its bottom face instead
    // (else a bottom microstrip over a plane reads the plane's thickness
    // as extra gap and its Z0 high). The slabs meet at the moved sheet,
    // so no sliver of mesh is left at the copper's other face.
    let plane_drop = |l: usize| -> f64 {
        let near = if l.abs_diff(m.from) <= l.abs_diff(m.to) {
            m.from
        } else {
            m.to
        };
        if m.planes[l] && near > l {
            stackup
                .copper_layers()
                .nth(l)
                .map(|c| c.thickness.mil())
                .unwrap_or(0.0)
        } else {
            0.0
        }
    };
    let at_sheet = |zm: f64| -> f64 {
        (0..nl)
            .find(|&l| (m.st.sheet[l] - zm).abs() < 1e-9)
            .map_or(0.0, plane_drop)
    };
    for (i, s) in m.st.slabs.iter().enumerate() {
        let top = if i == 0 {
            s.0 + t_top.min(s.1 - s.0)
        } else {
            s.0 + at_sheet(s.0)
        };
        let s1 = s.1 + at_sheet(s.1);
        solids.push(Solid {
            shape: Shape::Box {
                lo: [lo[0], lo[1], -s1 * MIL],
                hi: [hi[0], hi[1], -top * MIL],
            },
            fill: Fill::Dielectric {
                er: s.2,
                tand: if setup.lossy || setup.metal_loss {
                    s.3
                } else {
                    0.0
                },
            },
        });
    }
    let sig: Vec<[f64; 2]> = (site.signal.iter())
        .map(|c| [c[0] * MIL, c[1] * MIL])
        .collect();
    // Each signal via its own net (a pair: 1 and 2).
    for (k, c) in sig.iter().enumerate().filter(|_| !m.thru) {
        solids.push(Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: *c,
                r: m.rd * MIL,
                lo: z(m.via_bot),
                hi: z(m.via_top),
            },
            fill: Fill::Pec { net: 1 + k as u32 },
        });
    }
    for c in &site.ground {
        solids.push(Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [c[0] * MIL, c[1] * MIL],
                r: m.rd * MIL,
                lo: z(nl - 1),
                hi: z(0),
            },
            fill: Fill::Pec { net: 0 },
        });
    }
    let mut sheets = Vec::new();
    let rect = |x0: f64, x1: f64, y0: f64, y1: f64| vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    for l in 0..nl {
        if m.planes[l] {
            sheets.push(Sheet {
                axis: 2,
                at: z(l) - plane_drop(l) * MIL,
                poly: rect(lo[0], hi[0], lo[1], hi[1]),
                holes: if setup.antipad_oval && site.each == 2 {
                    (sig.chunks(2)).map(|p| (p[0], p[1], m.ra * MIL)).collect()
                } else {
                    sig.iter().map(|c| (*c, *c, m.ra * MIL)).collect()
                },
                disc: None,
                net: 0,
            });
        }
    }
    let mut pads = if m.thru {
        Vec::new()
    } else {
        vec![m.via_top, m.via_bot, m.from, m.to]
    };
    pads.sort();
    pads.dedup();
    for &l in &pads {
        for (k, c) in sig.iter().enumerate() {
            sheets.push(Sheet {
                axis: 2,
                at: z(l),
                poly: Vec::new(),
                holes: Vec::new(),
                disc: Some((*c, m.rp * MIL)),
                net: 1 + k as u32,
            });
        }
    }
    for (k, c) in sig.iter().enumerate() {
        let net = 1 + k as u32;
        for (t, &l) in [m.from, m.to].iter().enumerate() {
            let hw = m.w[t] / 2.0 * MIL;
            let (x0, x1) = if t == 0 { (lo[0], c[0]) } else { (c[0], hi[0]) };
            sheets.push(Sheet {
                axis: 2,
                at: z(l),
                poly: rect(x0, x1, c[1] - hw, c[1] + hw),
                holes: Vec::new(),
                disc: None,
                net,
            });
            // The copper's own thickness, below the sheet (where the
            // stack-up puts it: in the slab under an inner or top layer,
            // outside the board under the bottom one).
            let t_cu = stackup
                .copper_layers()
                .nth(l)
                .map(|c| c.thickness.mil())
                .unwrap_or(0.0)
                * MIL;
            if t_cu > 0.0 {
                solids.push(Solid {
                    shape: Shape::Box {
                        lo: [x0, c[1] - hw, z(l) - t_cu],
                        hi: [x1, c[1] + hw, z(l)],
                    },
                    fill: Fill::Pec { net },
                });
            }
        }
    }
    let port = |ch: usize, high: bool| {
        let c = if ch == 0 { 0.0 } else { away[0] };
        // Each channel's port ends halfway to the other.
        let half = away[1] / 2.0;
        let y = match (near, ch) {
            (None, _) => [lo[1], hi[1]],
            (_, 0) => [lo[1], half],
            _ => [half, hi[1]],
        };
        let first = (ch * site.each) as u32 + 1;
        Port {
            name: format!("P{}", 2 * ch + 1 + usize::from(high)),
            axis: 0,
            high,
            lo: [y[0], lo[2]],
            hi: [y[1], hi[2]],
            mode: if site.each == 2 {
                Mode::Diff {
                    plus: first,
                    minus: first + 1,
                }
            } else {
                Mode::Tem { signal: first }
            },
            deembed: if high { hi[0] - c } else { c - lo[0] },
            passive: false,
        }
    };
    // Lids over the air are perfect conductor (as in `line`): a radiation
    // wall that close soaks up the traces' fringing field.
    let wall_z = |_air: f64| Wall::Pec;
    Ok(Model {
        spec_ghz: None,
        lo,
        hi,
        walls: [
            Wall::Pec,
            Wall::Pec,
            Wall::Radiation,
            Wall::Radiation,
            wall_z(air_bot),
            wall_z(air_top),
        ],
        er: 1.0,
        solids,
        sheets,
        ports: (0..sig.len() / site.each)
            .flat_map(|ch| [port(ch, false), port(ch, true)])
            .collect(),
        copper: (setup.lossy || setup.metal_loss).then_some(Copper {
            rough_um: setup.rough_um,
            sigma: crate::filter_line::COPPER,
            walls: [false, false, false, false, air_bot <= 0.0, air_top <= 0.0],
        }),
        lumped: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wideband dielectrics: a laminate given at 1 GHz reads its own values
    /// there and a lower er at 10 GHz; air stays air.
    /// Where the double-precision factor has no room, the single one with
    /// GMRES gives the same fields.
    #[test]
    fn a_half_size_factor_solves_as_well() {
        let n = 400;
        let dof: Vec<Vec<Option<u32>>> = (0..n as u32 - 3)
            .map(|i| (i..i + 4).map(Some).collect())
            .collect();
        let mut a = Csr::pattern(n, &dof);
        for r in 0..n {
            for k in a.ptr[r]..a.ptr[r + 1] {
                let d = (a.col[k] as f64 - r as f64).abs();
                a.val[k] = c64::new(if d == 0.0 { 3.0 } else { -1.1 / d }, 0.05 / (1.0 + d));
            }
        }
        let rhs = faer::Mat::<c64>::from_fn(n, 2, |r, c| c64::new((r % 5) as f64, c as f64));
        let twin = Csr {
            ptr: a.ptr.clone(),
            col: a.col.clone(),
            val: a.val.clone(),
        };
        let x = sym_solve(n, a, &rhs, &[]).unwrap();
        let y = iter_solve(n, twin, &rhs, &[], &[], czero(), 1.0, None, Vec::new()).unwrap();
        for (p, q) in x.iter().flatten().zip(y.iter().flatten()) {
            assert!((p - q).norm() < 1e-5 * (1.0 + p.norm()), "{p} {q}");
        }
    }

    /// A dip between samples 100 MHz apart is found there, though the
    /// solver's own points are not among the samples.
    #[test]
    fn a_dip_falls_between_the_samples() {
        let f: Vec<f64> = (0..13).map(|i| 2.0 + 0.1 * i as f64).collect();
        let s = (f.iter())
            .map(|f| {
                let z = c64::new(52.0, 50.0 * 12.0 * (f / 2.55 - 2.55 / f));
                vec![(z - 50.0) / (z + 50.0)]
            })
            .collect();
        let r = Solution {
            ports: vec!["P1".into()],
            f,
            s,
            solved: vec![2.0, 2.61, 3.2],
            converged: true,
            missed: 0,
            passes: Vec::new(),
            info: Vec::new(),
            z_ref: None,
            tets: 0,
            unknowns: 0,
            fields: None,
            map: None,
            embedded: Vec::new(),
            slopes: None,
        };
        let (fd, db) = r.dip(0).unwrap();
        assert!((fd - 2.55).abs() < 0.002 && db < -30.0, "{fd} {db}");
    }

    #[test]
    fn a_dip_tells_its_coupling_q_and_how_sure_its_depth_is() {
        // A series resonance of 60 ohm and Q 20 behind some line: 50/60.
        for (r, turn) in [(60.0, 0.0), (60.0, 1.1), (35.0, -2.0)] {
            let f: Vec<f64> = (0..121).map(|k| 2.2 + k as f64 / 200.0).collect();
            let one = |f: &f64| {
                let z = c64::new(r, r * 20.0 * (f / 2.48 - 2.48 / f));
                (z - 50.0) / (z + 50.0) * c64::from_polar(1.0, turn * f / 2.48)
            };
            let sol = Solution {
                ports: vec!["P1".into()],
                s: f.iter().map(|f| vec![one(f)]).collect(),
                f,
                solved: Vec::new(),
                converged: true,
                missed: 0,
                passes: vec![Pass {
                    tets: 0,
                    unknowns: 0,
                    delta_s: Some(0.02),
                    s: Vec::new(),
                    seconds: 0.0,
                }],
                info: Vec::new(),
                z_ref: None,
                tets: 0,
                unknowns: 0,
                fields: None,
                map: None,
                embedded: Vec::new(),
                slopes: None,
            };
            let k = sol.resonance(0).unwrap();
            assert!((k.f - 2.48).abs() < 0.006, "{k:?}");
            assert!((k.coupling - 50.0 / r).abs() < 0.02 * 50.0 / r, "{k:?}");
            assert!((k.q - 20.0).abs() < 1.0, "{k:?}");
            // |S| is 10/110 there, give or take 0.02.
            if r == 60.0 {
                let (up, down) = sol.dip_range(0).unwrap();
                assert!((up + 19.09).abs() < 0.1, "{up}");
                assert!((down.unwrap() + 22.99).abs() < 0.1, "{down:?}");
            }
        }
    }

    #[test]
    fn wideband_dielectrics_move_with_frequency() {
        let mut m = line(LineKind::Microstrip, 43.3, 20.0, 4.3, 0.02, 400.0);
        m.spec_ghz = Some(1.0);
        let er = |m: &Model| {
            m.solids
                .iter()
                .find_map(|s| match s.fill {
                    Fill::Dielectric { er, tand } if er > 1.0 => Some((er, tand)),
                    _ => None,
                })
                .unwrap()
        };
        let (e1, d1) = er(&m.at_freq(1.0));
        assert!((e1 - 4.3).abs() < 1e-12 && (d1 - 0.02).abs() < 1e-12);
        let hi = m.at_freq(10.0);
        let (e10, _) = er(&hi);
        assert!(e10 < 4.3 - 0.05 && e10 > 4.0, "{e10}");
        assert_eq!(hi.spec_ghz, Some(10.0));
        assert_eq!(er(&hi.at_freq(10.0)).0, e10);
        m.spec_ghz = None;
        assert_eq!(er(&m.at_freq(10.0)).0, 4.3);
    }

    #[test]
    fn unknowns_follow_free_memory() {
        // Hadi's PC after a restart: about 3 GB free.
        assert_eq!(unknowns_for_bytes(3_000_000_000), 390_000);
        assert_eq!(unknowns_for_bytes(500_000_000), 150_000);
        assert_eq!(unknowns_for_bytes(16_000_000_000), 650_000);
        assert!(free_memory().is_some());
    }

    #[test]
    fn refine_keeps_mesh_conforming() {
        let mut m = kuhn(&[0.0, 1.0, 2.0], &[0.0, 1.0], &[0.0, 1.0]);
        let v0: f64 = m
            .tets
            .iter()
            .map(|t| tet_geo(t.map(|i| m.nodes[i as usize])).vol)
            .sum();
        let mut marked = vec![false; m.tets.len()];
        marked[0] = true;
        marked[7] = true;
        m.refine(&marked, &[]);
        m.refine(&[true; 3], &[(0, 1)]);
        let v1: f64 = m
            .tets
            .iter()
            .map(|t| tet_geo(t.map(|i| m.nodes[i as usize])).vol)
            .sum();
        assert!((v0 - v1).abs() < 1e-12);
        // Every interior face is shared by exactly two tets, boundary by one,
        // and no edge has a node at its midpoint (no hanging nodes).
        let mut faces: HashMap<[u32; 3], usize> = HashMap::new();
        for t in &m.tets {
            let mut s = *t;
            s.sort_unstable();
            for skip in 0..4 {
                let f: Vec<u32> = (0..4).filter(|&k| k != skip).map(|k| s[k]).collect();
                *faces.entry([f[0], f[1], f[2]]).or_default() += 1;
            }
        }
        let area: f64 = faces
            .iter()
            .filter(|(_, c)| **c == 1)
            .map(|(f, _)| {
                tri_geo([
                    m.nodes[f[0] as usize],
                    m.nodes[f[1] as usize],
                    m.nodes[f[2] as usize],
                ])
                .1
            })
            .sum();
        assert!((area - 10.0).abs() < 1e-9, "boundary area {area}");
        assert!(faces.values().all(|c| *c <= 2));
    }

    #[test]
    #[ignore]
    fn debug_waveguide_ports() {
        for len in [10.0, 20.0] {
            let m = waveguide(22.86, 10.16, len, None);
            let mesh = m.mesh(10.0, 3.0, 5.0, 100_000);
            let asm = assemble_mesh(&m, &mesh, 10.0, 2).unwrap();
            let zs: Vec<f64> = {
                let mut v: Vec<f64> = mesh.nodes.iter().map(|p| p[2]).collect();
                v.sort_by(|a, b| a.total_cmp(b));
                v.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
                v
            };
            eprintln!(
                "len {len}: {} tets, {} unknowns, z lines {:?}",
                asm.tets.len(),
                asm.n,
                zs
            );
            for (i, p) in asm.ports.iter().enumerate() {
                let area: f64 = p
                    .tris
                    .iter()
                    .map(|bf| tri_geo(face_nodes(&mesh, &bf.f)).1)
                    .sum();
                eprintln!(
                    "  port {i}: {} tris, area {:.4e} (want {:.4e}), beta {:.2}, ee {:.4e}, ee0 {:.4e}, norm {:.4e}",
                    p.tris.len(),
                    area,
                    22.86e-3 * 10.16e-3,
                    p.info.beta,
                    p.ee,
                    p.ee0,
                    p.norm
                );
            }
            let (_, _, s) = solve_at(&m, &mesh, 10.0, 2, Some(false), None).unwrap();
            eprintln!("  S11 {:.4} S21 {:.4}", s[0].norm(), s[2].norm());
        }
    }

    #[test]
    #[ignore]
    fn debug_microstrip_uniform() {
        // A 50 ohm microstrip, 400 mil, at 6 GHz, on uniform grids (no
        // adaptive passes): S11 against the cross-section's resolution.
        let m = line(LineKind::Microstrip, 43.3, 20.0, 3.55, 0.0, 400.0);
        for order in [1usize, 2] {
            for pa in [5.0, 10.0, 20.0, 30.0] {
                let mesh = m.mesh(6.0, if order == 2 { 3.0 } else { 6.0 }, pa, 2_000_000);
                let (asm, _, s) = solve_at(&m, &mesh, 6.0, order, Some(false), None).unwrap();
                eprintln!(
                    "order {order} per_axis {pa:>4}: {:>7} tets {:>7} unknowns  gap {:.3}  S11 {:.1} dB  |S21| {:.4}",
                    asm.tets.len(),
                    asm.n,
                    asm.ports[0].gap,
                    20.0 * s[0].norm().log10(),
                    s[2].norm()
                );
            }
        }
    }

    #[test]
    fn empty_waveguide_matches_analytic() {
        // WR-90 at 10 GHz, 20 mm long.
        let m = waveguide(22.86, 10.16, 20.0, None);
        let setup = Setup {
            f_adapt: 10.0,
            max_passes: 6,
            max_unknowns: 50_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |l| {
            eprintln!("{l}");
            true
        })
        .unwrap();
        let s = &r.s[0];
        let k0 = 2.0 * std::f64::consts::PI * 10e9 / C0;
        let beta = (k0 * k0 - (std::f64::consts::PI / 22.86e-3).powi(2)).sqrt();
        let want = c64::new((beta * 0.02).cos(), -(beta * 0.02).sin());
        eprintln!("S11 {:?} S21 {:?} want {:?}", s[0], s[2], want);
        assert!(s[0].norm() < 0.05, "S11 {}", s[0].norm());
        assert!((s[2] - want).norm() < 0.05, "S21 {:?}", s[2]);
    }

    #[test]
    fn a_pass_too_big_leaves_the_last_one() {
        let m = waveguide(22.86, 10.16, 20.0, None);
        let setup = Setup {
            f_adapt: 10.0,
            max_passes: 6,
            delta_s: 1e-9,
            max_unknowns: 40_000,
            ..Setup::default()
        };
        // Nothing free from the second pass on, till it has given up.
        let mut stayed = false;
        let r = solve(&m, &setup, |l| {
            if l.starts_with("pass 2") {
                SHORT.with(|s| s.set(Some(1000)));
            }
            if l.contains("staying with the last mesh") {
                stayed = true;
                SHORT.with(|s| s.set(None));
            }
            true
        });
        SHORT.with(|s| s.set(None));
        let r = r.unwrap();
        assert!(stayed && r.passes.len() == 2, "{}", r.passes.len());
        assert!((r.s[0][2].norm() - 1.0).abs() < 0.01);
    }

    #[test]
    fn pml_absorbs_waveguide_mode() {
        // WR-90 at 10 GHz ending in a 15 mm PML (a third of λg) on a
        // conductor: the wave goes in and does not come back.
        let mut m = waveguide(22.86, 10.16, 40.0, None);
        m.ports.truncate(1);
        m.walls[5] = Wall::Pml(15.0 * MM);
        let setup = Setup {
            f_adapt: 10.0,
            max_passes: 6,
            max_unknowns: 60_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        let s11 = r.s[0][0].norm();
        eprintln!("PML-terminated S11 {s11:.4}");
        assert!(s11 < 0.06, "S11 {s11}");
    }

    #[test]
    fn stripline_impedance() {
        // 50-ohm-ish stripline: w 8 mil in 20 mil Er 4 (Cohn ~ 47 ohm).
        let m = line(LineKind::Stripline, 8.0, 20.0, 4.0, 0.0, 200.0);
        let setup = Setup {
            f_adapt: 5.0,
            max_passes: 10,
            max_unknowns: 50_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |l| {
            eprintln!("{l}");
            true
        })
        .unwrap();
        let z = r.info[0][0].z0;
        let zc = crate::impedance::stripline(8.0, 0.0, 20.0, 4.0);
        eprintln!(
            "Z0 fem {z:.2} closed form {zc:.2} eeff {:.3} S11 {:.4} S21 {:.4}",
            r.info[0][0].eeff,
            r.s[0][0].norm(),
            r.s[0][2].norm()
        );
        assert!((r.info[0][0].eeff - 4.0).abs() < 0.05);
        // The exact zero-thickness value is 56.5 ohm; the edge singularity
        // keeps a first-order mesh a little low.
        assert!((z - 56.5).abs() < 0.04 * 56.5, "Z0 {z}");
        assert!(r.s[0][0].norm_sqr() + r.s[0][2].norm_sqr() > 0.98, "power");
        assert!(r.s[0][0].norm() < 0.08);
        assert!((r.s[0][2].norm() - 1.0).abs() < 0.03);
    }

    #[test]
    fn microstrip_modal_port_conserves_power() {
        // Inhomogeneous fill: the modal port keeps a lossless line lossless.
        let m = line(LineKind::Microstrip, 10.0, 5.0, 4.0, 0.0, 200.0);
        let setup = Setup {
            f_adapt: 5.0,
            max_unknowns: 40_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        let p = r.s[0][0].norm_sqr() + r.s[0][2].norm_sqr();
        assert!((p - 1.0).abs() < 0.005, "power {p}");
        // Refined by the passes (1.3x each, HFSS's sizing) the line's mesh
        // is uneven and reflects about -29 dB (0.030 at 40k unknowns, 0.034
        // at 60-80k, converged). The old sizing passed at 0.02 only because
        // its second pass never fitted: one uniform starting mesh, -65 dB.
        // uniform_microstrip_does_not_reflect holds a line to -41 dB.
        assert!(r.s[0][0].norm() < 0.04, "S11 {}", r.s[0][0].norm());
    }

    #[test]
    fn column_power_flags_gain() {
        let ok = [
            c64::new(0.1, 0.0),
            c64::new(0.0, 0.99),
            c64::new(0.0, 0.99),
            c64::new(0.1, 0.0),
        ];
        assert!(max_column_power(&ok) < PASSIVE_TOL);
        // 6.7 dB of "gain" through: the point the bad sweep showed.
        let bad = [
            c64::new(0.27, 0.0),
            c64::new(2.16, 0.0),
            c64::new(2.16, 0.0),
            c64::new(0.27, 0.0),
        ];
        assert!(max_column_power(&bad) > PASSIVE_TOL);
    }

    #[test]
    fn uniform_microstrip_does_not_reflect() {
        // A plain 50 ohm line, two wavelengths long: refining only near the
        // ports left the line's mesh impedance stepped there, and S11 read
        // -25 dB; refined all along, -41 dB at this test's 150k unknowns
        // (-54 dB at 300k).
        let m = line(LineKind::Microstrip, 43.3, 20.0, 3.55, 0.0, 400.0);
        let setup = Setup {
            f_adapt: 6.0,
            max_unknowns: 150_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        let s11 = 20.0 * r.s[0][0].norm().log10();
        assert!(s11 < -38.0, "S11 {s11:.1} dB");
        assert!(r.s[0][2].norm() > 0.998, "S21 {}", r.s[0][2].norm());
    }

    #[test]
    fn iterative_solver_matches_direct() {
        let m = line(LineKind::Microstrip, 10.0, 5.0, 4.0, 0.0, 200.0);
        let run = |it: bool| {
            let setup = Setup {
                f_adapt: 5.0,
                sweep: vec![1.0, 5.0],
                max_unknowns: 40_000,
                z_ref: None,
                iterative: Some(it),
                ..Setup::default()
            };
            solve(&m, &setup, |_| true).unwrap()
        };
        let (d, i) = (run(false), run(true));
        assert_eq!(d.unknowns, i.unknowns);
        for (a, b) in d.s.iter().zip(&i.s) {
            for (x, y) in a.iter().zip(b) {
                assert!((*x - *y).norm() < 1e-6, "{x} vs {y}");
            }
        }
    }

    /// A patch-like null (one resonance, Q 15, a line in front of it) comes
    /// back from ten even points between them; the solved points stay.
    #[test]
    fn sweep_interpolation_finds_a_resonance() {
        let info = PortInfo {
            z0: 50.0,
            eeff: 1.0,
            beta: 1.0,
        };
        let s = |f: f64| {
            let x = c64::new(0.0, 30.0 * (f / 2.47 - 2.47 / f));
            // Coupled to a reflection of 0.04 at resonance.
            let g = (c64::new(0.08, 0.0) - x) / (c64::new(2.0, 0.0) + x);
            g * c64::from_polar(1.0, -1.5 * f)
        };
        let solved: Vec<(f64, Vec<c64>, Vec<PortInfo>)> = (0..10)
            .map(|k| 2.0 + k as f64 / 9.0)
            .map(|x| (x, vec![s(x), s(x) * 0.5 + 0.1], vec![info]))
            .collect();
        let c = Interp::new(&solved);
        for (x, y, _) in &solved {
            assert!((c.at(*x)[0] - y[0]).norm() < 1e-12);
        }
        for k in 0..=500 {
            let f = 2.0 + k as f64 / 500.0;
            let g = c.at(f);
            assert!((g[0] - s(f)).norm() < 1e-4, "{f}: {} vs {}", g[0], s(f));
            assert!((g[1] - (s(f) * 0.5 + 0.1)).norm() < 1e-4);
        }
    }

    /// A smooth curve, few uneven points, one point and a constant.
    #[test]
    fn sweep_interpolation_of_smooth_curves() {
        let f = |x: f64| c64::new(1.0 + x - 0.3 * x * x, 0.5 * x);
        let info = PortInfo {
            z0: 50.0,
            eeff: 1.0,
            beta: 1.0,
        };
        let put = |xs: &[f64], y: &dyn Fn(f64) -> c64| {
            let v: Vec<_> = xs.iter().map(|&x| (x, vec![y(x)], vec![info])).collect();
            Interp::new(&v)
        };
        let c = put(&[0.5, 1.0, 2.5, 4.0, 7.0, 9.0], &f);
        for t in [0.7, 3.3, 5.0, 8.9] {
            let g = c.at(t)[0];
            assert!((g - f(t)).norm() < 1e-6, "{t}: {g} vs {}", f(t));
        }
        let one = c64::new(0.3, -0.1);
        for xs in [&[1.0][..], &[1.0, 2.0], &[1.0, 2.0, 3.0, 4.0, 5.0]] {
            let g = put(xs, &|_| one).at(1.7)[0];
            assert!((g - one).norm() < 1e-9, "{g}");
        }
    }

    #[test]
    fn cpw_matches_conformal_mapping() {
        // CPW w 10, g 5 mil on a thick (60 mil) Er 4 substrate: about the
        // half-space value, Er,eff (Er + 1) / 2 and Z0 from K(k')/K(k).
        let m = line_spec(&LineSpec {
            kind: LineKind::Cpw,
            w: 10.0,
            h: 60.0,
            er: 4.0,
            tand: 0.0,
            len: 150.0,
            gap: 5.0,
            pair: None,
        });
        let setup = Setup {
            f_adapt: 2.0,
            max_unknowns: 200_000,
            delta_s: 0.005,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        let agm = |mut a: f64, mut b: f64| {
            for _ in 0..30 {
                (a, b) = ((a + b) / 2.0, (a * b).sqrt());
            }
            a
        };
        let kk = |k: f64| std::f64::consts::PI / (2.0 * agm(1.0, (1.0 - k * k).sqrt()));
        let k: f64 = 10.0 / 20.0;
        let z = 30.0 * std::f64::consts::PI / 2.5f64.sqrt() * kk((1.0 - k * k).sqrt()) / kk(k);
        let i = r.info[0][0];
        eprintln!("CPW Z0 {:.2} want {z:.2}, eeff {:.3}", i.z0, i.eeff);
        assert!((i.eeff - 2.5).abs() < 0.15, "eeff {}", i.eeff);
        assert!((i.z0 - z).abs() < 0.06 * z, "Z0 {}", i.z0);
    }

    #[test]
    fn pairs_and_cpwg_ports() {
        // An edge-coupled microstrip pair: Zdiff a bit under twice the
        // single line's; a CPWG reads below the bare microstrip.
        let setup = Setup {
            f_adapt: 2.0,
            max_passes: 3,
            max_unknowns: 40_000,
            z_ref: None,
            ..Setup::default()
        };
        let z = |spec: LineSpec| solve(&line_spec(&spec), &setup, |_| true).unwrap().info[0][0].z0;
        let base = LineSpec {
            kind: LineKind::Microstrip,
            w: 10.0,
            h: 5.0,
            er: 4.0,
            tand: 0.0,
            len: 100.0,
            gap: 0.0,
            pair: None,
        };
        let single = z(base);
        let diff = z(LineSpec {
            pair: Some(5.0),
            ..base
        });
        let cpwg = z(LineSpec {
            kind: LineKind::Cpwg,
            gap: 4.0,
            ..base
        });
        eprintln!("single {single:.1} diff {diff:.1} cpwg {cpwg:.1}");
        assert!(diff > 1.4 * single && diff < 2.0 * single, "diff {diff}");
        assert!(cpwg < single && cpwg > 0.7 * single, "cpwg {cpwg}");
    }

    #[test]
    fn copper_loss_on_a_microstrip() {
        // 20 mil on 5 mil Er 4, 400 mil at 5 GHz, smooth copper on the
        // strip (both sides) and the ground: about 0.044 dB, all of it
        // the copper's (the fields check out: electric and magnetic
        // energy agree, and the strip and ground carry the same current).
        let mut m = line(LineKind::Microstrip, 20.0, 5.0, 4.0, 0.0, 400.0);
        m.copper = Some(Copper {
            rough_um: 0.0,
            sigma: crate::filter_line::COPPER,
            walls: [false, false, false, false, true, false],
        });
        let setup = Setup {
            f_adapt: 5.0,
            max_unknowns: 60_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        let db = -20.0 * r.s[0][2].norm().log10();
        assert!(db > 0.035 && db < 0.055, "copper loss {db} dB");
        // Rough copper loses more.
        m.copper = Some(Copper {
            rough_um: 2.0,
            sigma: crate::filter_line::COPPER,
            walls: [false, false, false, false, true, false],
        });
        let r = solve(&m, &setup, |_| true).unwrap();
        assert!(-20.0 * r.s[0][2].norm().log10() > 1.5 * db);
    }

    #[test]
    fn coax_port_sees_its_dielectric() {
        // A coax built as a metal rod with PTFE cut out of it and a pin:
        // the port's mode must take the PTFE as dielectric (Z0 about
        // 60/sqrt(2.1) ln(3/0.5) = 74 ohm), not as metal.
        let (ro, ri, er, len) = (3.0e-3, 0.5e-3, 2.1, 20e-3);
        let cyl = |r: f64, fill: Fill| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [0.0, 0.0],
                r,
                lo: 0.0,
                hi: len,
            },
            fill,
        };
        let w = ro + 0.3e-3;
        let port = |high: bool| Port {
            name: if high { "P2" } else { "P1" }.into(),
            axis: 2,
            high,
            lo: [-w, -w],
            hi: [w, w],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        let m = Model {
            spec_ghz: None,
            lo: [-w, -w, 0.0],
            hi: [w, w, len],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids: vec![
                cyl(w, Fill::Pec { net: 0 }),
                cyl(ro, Fill::Dielectric { er, tand: 0.0 }),
                cyl(ri, Fill::Pec { net: 1 }),
            ],
            sheets: Vec::new(),
            ports: vec![port(false), port(true)],
            copper: None,
            lumped: Vec::new(),
        };
        let setup = Setup {
            f_adapt: 2.0,
            max_passes: 2,
            max_unknowns: 60_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        let want = 60.0 / er.sqrt() * (ro / ri).ln();
        let z = r.info[0][0].z0;
        assert!(
            (z - want).abs() < 0.1 * want,
            "Z0 {z:.1} ohm, want {want:.1}"
        );
        assert!((r.info[0][0].eeff - er).abs() < 0.05);
    }

    /// Debug: a 74.2 ohm coax (0.5 / 3 mm, PTFE) at growing budgets: its
    /// port Z0 and S11 (a uniform line: S11 0) as the round metal is meshed.
    #[test]
    #[ignore]
    fn debug_coax_round_metal() {
        let (ro, ri, er, len) = (3.0e-3, 0.5e-3, 2.1, 20e-3);
        let cyl = |r: f64, fill: Fill| Solid {
            shape: Shape::Cyl {
                axis: 2,
                c: [0.0, 0.0],
                r,
                lo: 0.0,
                hi: len,
            },
            fill,
        };
        let w = ro + 0.3e-3;
        let port = |high: bool| Port {
            name: if high { "P2" } else { "P1" }.into(),
            axis: 2,
            high,
            lo: [-w, -w],
            hi: [w, w],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        let m = Model {
            spec_ghz: None,
            lo: [-w, -w, 0.0],
            hi: [w, w, len],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids: vec![
                cyl(w, Fill::Pec { net: 0 }),
                cyl(ro, Fill::Dielectric { er, tand: 0.0 }),
                cyl(ri, Fill::Pec { net: 1 }),
            ],
            sheets: Vec::new(),
            ports: vec![port(false), port(true)],
            copper: None,
            lumped: Vec::new(),
        };
        let want = 60.0 / er.sqrt() * (ro / ri).ln();
        for dof in [60_000, 240_000] {
            let setup = Setup {
                f_adapt: 2.0,
                max_passes: 6,
                max_unknowns: dof,
                z_ref: None,
                delta_s: 0.001,
                ..Setup::default()
            };
            let r = solve(&m, &setup, |_| true).unwrap();
            let p = r.passes.last().unwrap();
            eprintln!(
                "budget {dof}: {} passes, {} unknowns: Z0 {:.2} ohm (want {want:.2}, {:+.1}%), |S11| {:.4}",
                r.passes.len(),
                p.unknowns,
                r.info[0][0].z0,
                100.0 * (r.info[0][0].z0 / want - 1.0),
                r.s[0][0].norm()
            );
        }
    }

    /// Debug: a small 50 ohm PTFE coax (the SMA pin, 0.305 mm) through a
    /// metal block whose port faces are much larger than the coax. A
    /// uniform lossless line: |S11|² + |S21|² should be 1 at any length.
    #[test]
    #[ignore]
    fn debug_small_coax_big_face() {
        let ri = std::env::var("RI")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.1525)
            * 1e-3;
        let er = 2.05;
        let ro = std::env::var("RO")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v * 1e-3)
            .unwrap_or(ri * (50.0 * f64::sqrt(er) / 59.96).exp());
        let big = std::env::var("BIG").map(|v| v == "1").unwrap_or(true);
        let (hx, hz) = if big {
            (5.7e-3, 3.9e-3)
        } else {
            (ro + 0.3e-3, ro + 0.3e-3)
        };
        let dof: usize = std::env::var("DOF")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(150_000);
        let ax: usize = std::env::var("AXIS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        // Box corner for the axis: across (u, v) are the other two axes in
        // order.
        let corner = |u: f64, v: f64, w: f64| -> [f64; 3] {
            match ax {
                0 => [w, u, v],
                1 => [u, w, v],
                _ => [u, v, w],
            }
        };
        for len in [2.5e-3, 5.0e-3, 10.0e-3] {
            let cyl = |r: f64, fill: Fill| Solid {
                shape: Shape::Cyl {
                    axis: ax,
                    c: [0.0, 0.0],
                    r,
                    lo: 0.0,
                    hi: len,
                },
                fill,
            };
            let port = |high: bool| Port {
                name: if high { "P2" } else { "P1" }.into(),
                axis: ax,
                high,
                lo: [-hx, -hz],
                hi: [hx, hz],
                mode: Mode::Tem { signal: 1 },
                deembed: 0.0,
                passive: false,
            };
            let m = Model {
                spec_ghz: None,
                lo: corner(-hx, -hz, 0.0),
                hi: corner(hx, hz, len),
                walls: [Wall::Pec; 6],
                er: 1.0,
                solids: vec![
                    Solid {
                        shape: Shape::Box {
                            lo: corner(-hx, -hz, 0.0),
                            hi: corner(hx, hz, len),
                        },
                        fill: Fill::Pec { net: 0 },
                    },
                    cyl(ro, Fill::Dielectric { er, tand: 0.0 }),
                    cyl(ri, Fill::Pec { net: 1 }),
                ],
                sheets: Vec::new(),
                ports: vec![port(false), port(true)],
                copper: None,
                lumped: Vec::new(),
            };
            let setup = Setup {
                f_adapt: 2.0,
                max_passes: 4,
                max_unknowns: dof,
                z_ref: None,
                delta_s: 0.001,
                ..Setup::default()
            };
            let r = solve(&m, &setup, |_| true).unwrap();
            let p = r.passes.last().unwrap();
            let s11 = r.s[0][0].norm_sqr();
            let s21 = r.s[0][2].norm_sqr();
            eprintln!(
                "big {big} len {:.1} mm: {} passes, {} unknowns, Z0 {:.2}, eeff {:.3}, |S11|² {s11:.4}, |S21|² {s21:.4}, sum {:.4}",
                len * 1e3,
                r.passes.len(),
                p.unknowns,
                r.info[0][0].z0,
                r.info[0][0].eeff,
                s11 + s21
            );
        }
    }

    #[test]
    fn faceted_coax_port_is_lossless() {
        // The SMA pin's 50 ohm PTFE coax (0.305 mm pin) through a metal
        // block: a uniform lossless line, so |S11|² + |S21|² = 1. The port's
        // 2D mode once took its metal from the round shapes, not the faceted
        // mesh, and lost 9% of the power at the port.
        let (ri, er, len) = (0.1525e-3, 2.05, 3e-3);
        let ro = ri * (50.0 * f64::sqrt(er) / 59.96).exp();
        let h = ro + 0.3e-3;
        let cyl = |r: f64, fill: Fill| Solid {
            shape: Shape::Cyl {
                axis: 1,
                c: [0.0, 0.0],
                r,
                lo: 0.0,
                hi: len,
            },
            fill,
        };
        let port = |high: bool| Port {
            name: if high { "P2" } else { "P1" }.into(),
            axis: 1,
            high,
            lo: [-h, -h],
            hi: [h, h],
            mode: Mode::Tem { signal: 1 },
            deembed: 0.0,
            passive: false,
        };
        let m = Model {
            spec_ghz: None,
            lo: [-h, 0.0, -h],
            hi: [h, len, h],
            walls: [Wall::Pec; 6],
            er: 1.0,
            solids: vec![
                Solid {
                    shape: Shape::Box {
                        lo: [-h, 0.0, -h],
                        hi: [h, len, h],
                    },
                    fill: Fill::Pec { net: 0 },
                },
                cyl(ro, Fill::Dielectric { er, tand: 0.0 }),
                cyl(ri, Fill::Pec { net: 1 }),
            ],
            sheets: Vec::new(),
            ports: vec![port(false), port(true)],
            copper: None,
            lumped: Vec::new(),
        };
        let setup = Setup {
            f_adapt: 2.0,
            max_passes: 2,
            max_unknowns: 40_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        let sum = r.s[0][0].norm_sqr() + r.s[0][2].norm_sqr();
        assert!((sum - 1.0).abs() < 0.01, "|S11|² + |S21|² = {sum:.4}");
        let e = r.info[0][0].eeff;
        // At 40k unknowns the PTFE's faceted outline reads about 1.6% low
        // (2.016); it reaches 2.050 at 100k.
        assert!((e - er).abs() < 0.05, "eeff {e:.4}");
        let z = r.info[0][0].z0;
        assert!((z - 50.0).abs() < 2.0, "Z0 {z:.2}");
    }

    #[test]
    fn upright_lumped_port_terminates_a_line() {
        // A 50 ohm-ish microstrip ending in a 50 ohm lumped port standing
        // between the strip's end and the ground (the plane y = const, its
        // current along z): lossless, reciprocal, and close to a match.
        let (w, h, len, stop) = (10.0, 5.0, 200.0, 180.0);
        let mut m = line(LineKind::Microstrip, w, h, 4.0, 0.0, len);
        let x0 = m.sheets[0].poly[0][0];
        let x1 = m.sheets[0].poly[1][0];
        m.sheets[0].poly = vec![[x0, 0.0], [x1, 0.0], [x1, stop * MIL], [x0, stop * MIL]];
        m.ports.pop();
        m.lumped.push(Lumped {
            film: false,
            name: "R".into(),
            axis: 1,
            z: stop * MIL,
            lo: [x0, 0.0],
            hi: [x1, h * MIL],
            dir: 1,
            r: 50.0,
        });
        let setup = Setup {
            f_adapt: 2.0,
            max_unknowns: 60_000,
            z_ref: Some(50.0),
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        assert_eq!(r.n(), 2);
        let s = &r.s[0];
        assert!(
            (s[1] - s[2]).norm() < 0.01,
            "reciprocal: {:?} {:?}",
            s[1],
            s[2]
        );
        for c in 0..2 {
            let p = s[c].norm_sqr() + s[2 + c].norm_sqr();
            assert!((p - 1.0).abs() < 0.01, "column {c} power {p}");
        }
        assert!(s[0].norm() < 0.25, "S11 {}", s[0].norm());
    }

    #[test]
    fn lumped_port_in_a_gap() {
        // A microstrip with a 10 mil gap in the middle, a lumped port
        // across it: shorted it is the whole line, open it blocks.
        let mut m = line(LineKind::Microstrip, 10.0, 5.0, 4.0, 0.0, 200.0);
        let sh = m.sheets[0].clone();
        let (y0, y1) = (95.0 * MIL, 105.0 * MIL);
        let half = |a: f64, b: f64| {
            let mut s = sh.clone();
            let (x0, x1) = (s.poly[0][0], s.poly[1][0]);
            s.poly = vec![[x0, a], [x1, a], [x1, b], [x0, b]];
            s
        };
        m.sheets = vec![half(0.0, y0), half(y1, 200.0 * MIL)];
        let (x0, x1) = (sh.poly[0][0], sh.poly[1][0]);
        m.lumped.push(Lumped {
            film: false,
            name: "L1".into(),
            axis: 2,
            z: sh.at,
            lo: [x0, y0],
            hi: [x1, y1],
            dir: 1,
            r: 50.0,
        });
        let setup = Setup {
            f_adapt: 5.0,
            max_unknowns: 50_000,
            z_ref: None,
            ..Setup::default()
        };
        let r = solve(&m, &setup, |_| true).unwrap();
        assert_eq!(r.n(), 3);
        let s = &r.s[0];
        // Reciprocal and passive.
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            assert!((s[i * 3 + j] - s[j * 3 + i]).norm() < 0.002, "S{i}{j}");
        }
        for c in 0..3 {
            let p: f64 = (0..3).map(|q| s[q * 3 + c].norm_sqr()).sum();
            assert!((p - 1.0).abs() < 0.002, "column {c} power {p}");
        }
        let short = terminate(s, 3, &[(2, c64::new(-1.0, 0.0))]);
        let open = terminate(s, 3, &[(2, c64::new(1.0, 0.0))]);
        assert!(short[2].norm() > 0.97, "shorted S21 {}", short[2].norm());
        assert!(open[2].norm() < 0.5, "open S21 {}", open[2].norm());
    }
}
