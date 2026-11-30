//! Optimisers for expensive objectives (a 3D FEM solve each): genetic
//! algorithm, particle swarm, CMA-ES, Nelder-Mead, pattern search and
//! Bayesian optimisation (a Gaussian process, Matern 5/2, with an upper
//! confidence bound, as the bayes_opt library does). All maximise `f` over
//! a box of parameters, each snapped to its step; designs already seen are
//! not solved again, and every method stops at the budget.

// Matrix and vector arithmetic by index reads plainer here.
#![allow(clippy::needless_range_loop)]

use std::collections::HashMap;

/// The parameters: names, bounds and steps.
#[derive(Clone, Debug)]
pub struct Space {
    pub names: Vec<String>,
    pub lo: Vec<f64>,
    pub hi: Vec<f64>,
    pub step: Vec<f64>,
}

impl Space {
    pub fn dim(&self) -> usize {
        self.names.len()
    }

    /// A point of the unit cube as parameter values, snapped to the steps.
    pub fn from_unit(&self, x: &[f64]) -> Vec<f64> {
        (0..self.dim())
            .map(|i| {
                let v = self.lo[i] + x[i].clamp(0.0, 1.0) * (self.hi[i] - self.lo[i]);
                let s = self.step[i];
                if s > 0.0 {
                    ((v / s).round() * s).clamp(self.lo[i], self.hi[i])
                } else {
                    v
                }
            })
            .collect()
    }

    pub fn to_unit(&self, p: &[f64]) -> Vec<f64> {
        (0..self.dim())
            .map(|i| ((p[i] - self.lo[i]) / (self.hi[i] - self.lo[i]).max(1e-300)).clamp(0.0, 1.0))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Genetic,
    Swarm,
    CmaEs,
    NelderMead,
    Pattern,
    Bayes,
}

impl Method {
    pub const ALL: [Method; 6] = [
        Method::Bayes,
        Method::NelderMead,
        Method::CmaEs,
        Method::Genetic,
        Method::Swarm,
        Method::Pattern,
    ];

    pub fn parse(s: &str) -> Option<Method> {
        Some(match s.to_ascii_lowercase().as_str() {
            "ga" | "genetic" => Method::Genetic,
            "pso" | "swarm" => Method::Swarm,
            "cmaes" | "cma-es" | "cma" => Method::CmaEs,
            "nm" | "nelder-mead" | "neldermead" | "simplex" => Method::NelderMead,
            "pattern" => Method::Pattern,
            "bo" | "bayes" | "bayesian" => Method::Bayes,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Method::Genetic => "genetic algorithm",
            Method::Swarm => "particle swarm",
            Method::CmaEs => "CMA-ES",
            Method::NelderMead => "Nelder-Mead",
            Method::Pattern => "pattern search",
            Method::Bayes => "Bayesian (GP, UCB)",
        }
    }
}

/// One evaluated design.
#[derive(Clone, Debug)]
pub struct Eval {
    pub params: Vec<f64>,
    pub value: f64,
}

/// What a run found: every new evaluation in order, and the best.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub history: Vec<Eval>,
    pub best: Eval,
}

/// A small, seeded random source (xorshift64*).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let (a, b) = (self.uniform().max(1e-300), self.uniform());
        (-2.0 * a.ln()).sqrt() * (2.0 * std::f64::consts::PI * b).cos()
    }
    fn below(&mut self, n: usize) -> usize {
        (self.uniform() * n as f64) as usize % n.max(1)
    }
}

/// The objective behind a cache and the budget: `None` once spent.
struct Budget<'a> {
    space: &'a Space,
    f: &'a mut dyn FnMut(&[f64]) -> Option<f64>,
    seen: HashMap<Vec<i64>, f64>,
    history: Vec<Eval>,
    budget: usize,
    stopped: bool,
    /// Every call, seen or new: a method circling designs it has already
    /// seen stops after 40 calls per budgeted solve.
    calls: usize,
}

impl Budget<'_> {
    fn key(&self, p: &[f64]) -> Vec<i64> {
        p.iter()
            .zip(&self.space.step)
            .map(|(v, s)| (v / if *s > 0.0 { *s } else { 1e-9 }).round() as i64)
            .collect()
    }

    /// The value at a unit-cube point.
    fn eval(&mut self, x: &[f64]) -> Option<f64> {
        self.calls += 1;
        if self.calls > 40 * self.budget.max(1) {
            self.stopped = true;
            return None;
        }
        let p = self.space.from_unit(x);
        let k = self.key(&p);
        if let Some(v) = self.seen.get(&k) {
            return Some(*v);
        }
        if self.stopped || self.history.len() >= self.budget {
            return None;
        }
        let Some(v) = (self.f)(&p) else {
            self.stopped = true;
            return None;
        };
        let v = if v.is_finite() { v } else { -1e9 };
        self.seen.insert(k, v);
        self.history.push(Eval {
            params: p,
            value: v,
        });
        Some(v)
    }

    fn left(&self) -> bool {
        !self.stopped && self.history.len() < self.budget
    }
}

/// Maximises `f` over `space` with `method`, at most `budget` new
/// evaluations, from `start` (parameter values; the box's centre if
/// None). `known` are designs already evaluated (not counted, not solved
/// again; the Bayesian method learns from them). `f` returns None to stop.
pub fn run(
    method: Method,
    space: &Space,
    start: Option<&[f64]>,
    known: &[Eval],
    budget: usize,
    seed: u64,
    f: &mut dyn FnMut(&[f64]) -> Option<f64>,
) -> Outcome {
    let mut b = Budget {
        space,
        f,
        seen: HashMap::new(),
        history: Vec::new(),
        budget,
        stopped: false,
        calls: 0,
    };
    for e in known {
        let k = b.key(&e.params);
        b.seen.insert(k, e.value);
    }
    let x0 = match start {
        Some(p) => space.to_unit(p),
        None => vec![0.5; space.dim()],
    };
    let mut rng = Rng::new(seed);
    match method {
        Method::Genetic => genetic(&mut b, &x0, &mut rng),
        Method::Swarm => swarm(&mut b, &x0, &mut rng),
        Method::CmaEs => cmaes(&mut b, &x0, &mut rng),
        Method::NelderMead => nelder_mead(&mut b, &x0),
        Method::Pattern => pattern(&mut b, &x0),
        Method::Bayes => bayes(&mut b, &x0, known, &mut rng),
    }
    let best = b
        .history
        .iter()
        .chain(known)
        .max_by(|a, c| a.value.total_cmp(&c.value))
        .cloned()
        .unwrap_or(Eval {
            params: space.from_unit(&x0),
            value: f64::NEG_INFINITY,
        });
    Outcome {
        history: b.history,
        best,
    }
}

fn clamp01(x: &mut [f64]) {
    for v in x {
        *v = v.clamp(0.0, 1.0);
    }
}

fn genetic(b: &mut Budget, x0: &[f64], rng: &mut Rng) {
    let n = x0.len();
    let mut pop: Vec<Vec<f64>> = std::iter::once(x0.to_vec())
        .chain((0..9).map(|_| (0..n).map(|_| rng.uniform()).collect()))
        .collect();
    while b.left() {
        let mut ys = Vec::with_capacity(pop.len());
        for x in &pop {
            match b.eval(x) {
                Some(y) => ys.push(y),
                None => return,
            }
        }
        let mut order: Vec<usize> = (0..pop.len()).collect();
        order.sort_by(|&i, &j| ys[j].total_cmp(&ys[i]));
        let mut next = vec![pop[order[0]].clone(), pop[order[1]].clone()];
        let pick = |rng: &mut Rng| {
            (0..3)
                .map(|_| rng.below(pop.len()))
                .max_by(|&i, &j| ys[i].total_cmp(&ys[j]))
                .unwrap_or(0)
        };
        while next.len() < pop.len() {
            let (a, c) = (&pop[pick(rng)], &pop[pick(rng)]);
            // Blend crossover (BLX-0.4), then Gaussian mutation.
            let mut child: Vec<f64> = (0..n)
                .map(|i| {
                    let (lo, hi) = (a[i].min(c[i]), a[i].max(c[i]));
                    let w = hi - lo;
                    lo - 0.4 * w + rng.uniform() * 1.8 * w
                })
                .collect();
            for v in child.iter_mut() {
                if rng.uniform() < 0.3 {
                    *v += 0.08 * rng.normal();
                }
            }
            clamp01(&mut child);
            next.push(child);
        }
        pop = next;
    }
}

fn swarm(b: &mut Budget, x0: &[f64], rng: &mut Rng) {
    let (n, k) = (x0.len(), 8);
    let mut x: Vec<Vec<f64>> = std::iter::once(x0.to_vec())
        .chain((1..k).map(|_| (0..n).map(|_| rng.uniform()).collect()))
        .collect();
    let mut v: Vec<Vec<f64>> = (0..k)
        .map(|_| (0..n).map(|_| 0.1 * rng.normal()).collect())
        .collect();
    let mut pb = x.clone();
    let mut pby = vec![f64::NEG_INFINITY; k];
    let (mut gb, mut gby) = (x[0].clone(), f64::NEG_INFINITY);
    while b.left() {
        for i in 0..k {
            let Some(y) = b.eval(&x[i]) else { return };
            if y > pby[i] {
                pb[i] = x[i].clone();
                pby[i] = y;
            }
            if y > gby {
                gb = x[i].clone();
                gby = y;
            }
        }
        for i in 0..k {
            for d in 0..n {
                v[i][d] = 0.6 * v[i][d]
                    + 1.5 * rng.uniform() * (pb[i][d] - x[i][d])
                    + 1.5 * rng.uniform() * (gb[d] - x[i][d]);
                x[i][d] = (x[i][d] + v[i][d]).clamp(0.0, 1.0);
            }
        }
    }
}

/// Eigen-decomposition of a small symmetric matrix (Jacobi): values and
/// column vectors.
fn sym_eigen(a: &[Vec<f64>]) -> (Vec<f64>, Vec<Vec<f64>>) {
    let n = a.len();
    let mut m = a.to_vec();
    let mut v: Vec<Vec<f64>> = (0..n)
        .map(|i| (0..n).map(|j| if i == j { 1.0 } else { 0.0 }).collect())
        .collect();
    for _ in 0..100 {
        let mut off = 0.0;
        for i in 0..n {
            for j in i + 1..n {
                off += m[i][j] * m[i][j];
            }
        }
        if off < 1e-22 {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                if m[p][q].abs() < 1e-300 {
                    continue;
                }
                let th = (m[q][q] - m[p][p]) / (2.0 * m[p][q]);
                let t = th.signum() / (th.abs() + (th * th + 1.0).sqrt());
                let t = if th == 0.0 { 1.0 } else { t };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..n {
                    let (mkp, mkq) = (m[k][p], m[k][q]);
                    m[k][p] = c * mkp - s * mkq;
                    m[k][q] = s * mkp + c * mkq;
                }
                for k in 0..n {
                    let (mpk, mqk) = (m[p][k], m[q][k]);
                    m[p][k] = c * mpk - s * mqk;
                    m[q][k] = s * mpk + c * mqk;
                }
                for row in v.iter_mut() {
                    let (vp, vq) = (row[p], row[q]);
                    row[p] = c * vp - s * vq;
                    row[q] = s * vp + c * vq;
                }
            }
        }
    }
    ((0..n).map(|i| m[i][i]).collect(), v)
}

fn cmaes(b: &mut Budget, x0: &[f64], rng: &mut Rng) {
    let nd = x0.len();
    let ndf = nd as f64;
    let lam = 4 + (3.0 * ndf.ln()) as usize;
    let mu = lam / 2;
    let mut w: Vec<f64> = (1..=mu)
        .map(|i| (mu as f64 + 0.5).ln() - (i as f64).ln())
        .collect();
    let ws: f64 = w.iter().sum();
    w.iter_mut().for_each(|v| *v /= ws);
    let mueff = 1.0 / w.iter().map(|v| v * v).sum::<f64>();
    let (cc, cs) = (4.0 / (ndf + 4.0), (mueff + 2.0) / (ndf + mueff + 5.0));
    let c1 = 2.0 / ((ndf + 1.3).powi(2) + mueff);
    let cmu = (1.0 - c1).min(2.0 * (mueff - 2.0 + 1.0 / mueff) / ((ndf + 2.0).powi(2) + mueff));
    let ds = 1.0 + 2.0 * (((mueff - 1.0) / (ndf + 1.0)).sqrt() - 1.0).max(0.0) + cs;
    let chin = ndf.sqrt() * (1.0 - 1.0 / (4.0 * ndf) + 1.0 / (21.0 * ndf * ndf));
    let mut m = x0.to_vec();
    let mut sigma = 0.2;
    let mut c: Vec<Vec<f64>> = (0..nd)
        .map(|i| (0..nd).map(|j| if i == j { 1.0 } else { 0.0 }).collect())
        .collect();
    let (mut pc, mut ps) = (vec![0.0; nd], vec![0.0; nd]);
    let mut gen = 0usize;
    while b.left() {
        gen += 1;
        let (d2, bm) = sym_eigen(&c);
        let d: Vec<f64> = d2.iter().map(|v| v.max(1e-12).sqrt()).collect();
        let mut xs = Vec::with_capacity(lam);
        let mut fs = Vec::with_capacity(lam);
        for _ in 0..lam {
            let z: Vec<f64> = (0..nd).map(|_| rng.normal()).collect();
            let mut x: Vec<f64> = (0..nd)
                .map(|i| m[i] + sigma * (0..nd).map(|k| bm[i][k] * d[k] * z[k]).sum::<f64>())
                .collect();
            clamp01(&mut x);
            let Some(f) = b.eval(&x) else { return };
            xs.push(x);
            fs.push(f);
        }
        let mut idx: Vec<usize> = (0..lam).collect();
        idx.sort_by(|&i, &j| fs[j].total_cmp(&fs[i]));
        let old = m.clone();
        m = (0..nd)
            .map(|i| (0..mu).map(|k| w[k] * xs[idx[k]][i]).sum())
            .collect();
        let yw: Vec<f64> = (0..nd).map(|i| (m[i] - old[i]) / sigma).collect();
        // C^-1/2 yw = B D^-1 B' yw.
        let bty: Vec<f64> = (0..nd)
            .map(|k| (0..nd).map(|i| bm[i][k] * yw[i]).sum::<f64>() / d[k])
            .collect();
        let inv: Vec<f64> = (0..nd)
            .map(|i| (0..nd).map(|k| bm[i][k] * bty[k]).sum())
            .collect();
        let a = (cs * (2.0 - cs) * mueff).sqrt();
        for i in 0..nd {
            ps[i] = (1.0 - cs) * ps[i] + a * inv[i];
        }
        let psn = ps.iter().map(|v| v * v).sum::<f64>().sqrt();
        let hs =
            psn / (1.0 - (1.0 - cs).powi(2 * gen as i32)).sqrt() / chin < 1.4 + 2.0 / (ndf + 1.0);
        let a2 = if hs {
            (cc * (2.0 - cc) * mueff).sqrt()
        } else {
            0.0
        };
        for i in 0..nd {
            pc[i] = (1.0 - cc) * pc[i] + a2 * yw[i];
        }
        for i in 0..nd {
            for j in 0..nd {
                let rank_mu: f64 = (0..mu)
                    .map(|k| {
                        w[k] * (xs[idx[k]][i] - old[i]) * (xs[idx[k]][j] - old[j]) / (sigma * sigma)
                    })
                    .sum();
                c[i][j] = (1.0 - c1 - cmu) * c[i][j] + c1 * pc[i] * pc[j] + cmu * rank_mu;
            }
        }
        sigma = (sigma * ((cs / ds) * (psn / chin - 1.0)).exp()).clamp(0.01, 0.5);
    }
}

fn nelder_mead(b: &mut Budget, x0: &[f64]) {
    let nd = x0.len();
    let mut s: Vec<Vec<f64>> = vec![x0.to_vec()];
    for i in 0..nd {
        let mut x = x0.to_vec();
        x[i] = if x[i] + 0.12 <= 1.0 {
            x[i] + 0.12
        } else {
            x[i] - 0.12
        };
        s.push(x);
    }
    // Minimise -f.
    let mut f = Vec::new();
    for x in &s {
        let Some(y) = b.eval(x) else { return };
        f.push(-y);
    }
    let comb = |a: &[f64], c: &[f64], t: f64| -> Vec<f64> {
        let mut x: Vec<f64> = a.iter().zip(c).map(|(p, q)| p + t * (q - p)).collect();
        clamp01(&mut x);
        x
    };
    while b.left() {
        let mut o: Vec<usize> = (0..s.len()).collect();
        o.sort_by(|&i, &j| f[i].total_cmp(&f[j]));
        s = o.iter().map(|&i| s[i].clone()).collect();
        f = o.iter().map(|&i| f[i]).collect();
        let worst = s[nd].clone();
        let c: Vec<f64> = (0..nd)
            .map(|i| s[..nd].iter().map(|x| x[i]).sum::<f64>() / nd as f64)
            .collect();
        let xr = comb(&c, &worst, -1.0);
        let Some(fr) = b.eval(&xr).map(|v| -v) else {
            return;
        };
        if fr < f[0] {
            let xe = comb(&c, &worst, -2.0);
            let Some(fe) = b.eval(&xe).map(|v| -v) else {
                return;
            };
            if fe < fr {
                s[nd] = xe;
                f[nd] = fe;
            } else {
                s[nd] = xr;
                f[nd] = fr;
            }
        } else if fr < f[nd - 1] {
            s[nd] = xr;
            f[nd] = fr;
        } else {
            let xc = comb(&c, &worst, 0.5);
            let Some(fc) = b.eval(&xc).map(|v| -v) else {
                return;
            };
            if fc < f[nd] {
                s[nd] = xc;
                f[nd] = fc;
            } else {
                for i in 1..=nd {
                    s[i] = comb(&s[0].clone(), &s[i], 0.5);
                    let Some(y) = b.eval(&s[i]) else { return };
                    f[i] = -y;
                }
            }
        }
    }
}

fn pattern(b: &mut Budget, x0: &[f64]) {
    let mut x = x0.to_vec();
    let Some(mut fx) = b.eval(&x) else { return };
    let mut step = 0.1;
    while b.left() && step > 0.01 {
        let mut improved = false;
        'dims: for i in 0..x.len() {
            for s in [1.0, -1.0] {
                let mut y = x.clone();
                y[i] = (y[i] + s * step).clamp(0.0, 1.0);
                let Some(fy) = b.eval(&y) else { return };
                if fy > fx {
                    // Keep going the same way.
                    let mut z: Vec<f64> = y.iter().zip(&x).map(|(a, c)| 2.0 * a - c).collect();
                    clamp01(&mut z);
                    x = y;
                    fx = fy;
                    if let Some(fz) = b.eval(&z) {
                        if fz > fx {
                            x = z;
                            fx = fz;
                        }
                    }
                    improved = true;
                    break 'dims;
                }
            }
        }
        if !improved {
            step /= 2.0;
        }
    }
}

/// A fitted process: length scale, Cholesky factor, weights, likelihood.
type GpFit = (f64, Vec<Vec<f64>>, Vec<f64>, f64);

/// Matern 5/2 correlation at distance r over length scale l.
fn matern52(r: f64, l: f64) -> f64 {
    let s = 5f64.sqrt() * r / l;
    (1.0 + s + s * s / 3.0) * (-s).exp()
}

/// Cholesky factor (lower) of a symmetric positive matrix, or None.
fn cholesky(k: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = k.len();
    let mut l = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let s: f64 = (0..j).map(|p| l[i][p] * l[j][p]).sum();
            if i == j {
                let d = k[i][i] - s;
                if d <= 0.0 {
                    return None;
                }
                l[i][i] = d.sqrt();
            } else {
                l[i][j] = (k[i][j] - s) / l[j][j];
            }
        }
    }
    Some(l)
}

fn forward(l: &[Vec<f64>], b: &[f64]) -> Vec<f64> {
    let n = b.len();
    let mut y = vec![0.0; n];
    for i in 0..n {
        y[i] = (b[i] - (0..i).map(|j| l[i][j] * y[j]).sum::<f64>()) / l[i][i];
    }
    y
}

fn backward(l: &[Vec<f64>], y: &[f64]) -> Vec<f64> {
    let n = y.len();
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        x[i] = (y[i] - (i + 1..n).map(|j| l[j][i] * x[j]).sum::<f64>()) / l[i][i];
    }
    x
}

fn dist(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(p, q)| (p - q) * (p - q))
        .sum::<f64>()
        .sqrt()
}

/// Bayesian optimisation: 5 random designs (and the start) first, then
/// each step fits a Gaussian process (Matern 5/2, its length scale by
/// maximum likelihood, the values normalised) and solves where the upper
/// confidence bound μ + 2.576 σ is highest (random and local candidates).
fn bayes(b: &mut Budget, x0: &[f64], known: &[Eval], rng: &mut Rng) {
    let n = x0.len();
    let mut xs: Vec<Vec<f64>> = known.iter().map(|e| b.space.to_unit(&e.params)).collect();
    let mut ys: Vec<f64> = known.iter().map(|e| e.value).collect();
    let mut init: Vec<Vec<f64>> = vec![x0.to_vec()];
    for _ in 0..5 {
        init.push((0..n).map(|_| rng.uniform()).collect());
    }
    for x in init {
        if xs.len() >= 6 {
            break;
        }
        let Some(y) = b.eval(&x) else { return };
        xs.push(b.space.to_unit(&b.space.from_unit(&x)));
        ys.push(y);
    }
    while b.left() {
        let m = ys.iter().sum::<f64>() / ys.len() as f64;
        let sd = (ys.iter().map(|y| (y - m) * (y - m)).sum::<f64>() / ys.len() as f64)
            .sqrt()
            .max(1e-9);
        let yn: Vec<f64> = ys.iter().map(|y| (y - m) / sd).collect();
        // Length scale by likelihood.
        let mut fit: Option<GpFit> = None;
        for l in [0.08, 0.12, 0.18, 0.25, 0.35, 0.5, 0.7, 1.0] {
            let k: Vec<Vec<f64>> = (0..xs.len())
                .map(|i| {
                    (0..xs.len())
                        .map(|j| {
                            matern52(dist(&xs[i], &xs[j]), l) + if i == j { 1e-6 } else { 0.0 }
                        })
                        .collect()
                })
                .collect();
            let Some(ch) = cholesky(&k) else { continue };
            let a = backward(&ch, &forward(&ch, &yn));
            let ll = -0.5 * yn.iter().zip(&a).map(|(p, q)| p * q).sum::<f64>()
                - (0..xs.len()).map(|i| ch[i][i].ln()).sum::<f64>();
            if fit.as_ref().is_none_or(|f| ll > f.3) {
                fit = Some((l, ch, a, ll));
            }
        }
        let Some((l, ch, a, _)) = fit else { return };
        let best = (0..ys.len())
            .max_by(|&i, &j| ys[i].total_cmp(&ys[j]))
            .unwrap_or(0);
        let mut pick: Option<(f64, Vec<f64>)> = None;
        for c in 0..4000 {
            let mut x: Vec<f64> = if c < 2500 {
                (0..n).map(|_| rng.uniform()).collect()
            } else {
                xs[best].iter().map(|v| v + 0.05 * rng.normal()).collect()
            };
            clamp01(&mut x);
            let x = b.space.to_unit(&b.space.from_unit(&x));
            if b.seen.contains_key(&b.key(&b.space.from_unit(&x))) {
                continue;
            }
            let ks: Vec<f64> = xs.iter().map(|p| matern52(dist(p, &x), l)).collect();
            let mu: f64 = ks.iter().zip(&a).map(|(p, q)| p * q).sum();
            let v = forward(&ch, &ks);
            let var = (1.0 - v.iter().map(|t| t * t).sum::<f64>()).max(1e-12);
            let ucb = mu + 2.576 * var.sqrt();
            if pick.as_ref().is_none_or(|p| ucb > p.0) {
                pick = Some((ucb, x));
            }
        }
        let Some((_, x)) = pick else { return };
        let Some(y) = b.eval(&x) else { return };
        xs.push(x);
        ys.push(y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth bump with its top at (0.3, 0.7, 0.55) in a 0-10 box.
    fn bump(p: &[f64]) -> f64 {
        let t = [3.0, 7.0, 5.5];
        -p.iter().zip(t).map(|(a, c)| (a - c) * (a - c)).sum::<f64>()
    }

    #[test]
    fn every_method_climbs_a_bump() {
        let space = Space {
            names: vec!["a".into(), "b".into(), "c".into()],
            lo: vec![0.0; 3],
            hi: vec![10.0; 3],
            step: vec![0.1; 3],
        };
        for m in Method::ALL {
            let mut calls = 0;
            let mut f = |p: &[f64]| {
                calls += 1;
                Some(bump(p))
            };
            let o = run(m, &space, Some(&[5.0, 5.0, 5.0]), &[], 60, 7, &mut f);
            assert!(o.history.len() <= 60, "{m:?}");
            assert_eq!(calls, o.history.len(), "{m:?}: a design solved twice");
            // From -9.25 at the start to near the top.
            assert!(o.best.value > -1.5, "{m:?}: best {:?}", o.best);
        }
        // Stopping early ends the run.
        let mut n = 0;
        let mut f = |p: &[f64]| {
            n += 1;
            (n < 4).then(|| bump(p))
        };
        let o = run(Method::Bayes, &space, None, &[], 50, 1, &mut f);
        assert_eq!(o.history.len(), 3);
    }
}
