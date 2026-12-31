//! A sparse factor of a complex symmetric (not Hermitian) matrix, as the
//! field solvers make them: A = L D Lᵀ, D of small full blocks. It works
//! front by front up the elimination tree (multifrontal), separate
//! branches on separate threads and the big fronts at the top split into
//! tiles, so nearly all of the work is dense products on every core.
//! Rows are pivoted inside each D block (`NB` unknowns) only: enough for
//! FEM matrices, and the pattern stays the one worked out beforehand.

use faer::linalg::solvers::Solve;
use faer::{c32, c64, Accum, Par};
use rayon::prelude::*;
use std::sync::OnceLock;

/// Single or double precision complex numbers.
pub(crate) trait Cx:
    faer::traits::ComplexField
    + Copy
    + std::ops::Add<Output = Self>
    + std::ops::Mul<Output = Self>
    + std::ops::AddAssign
    + std::ops::SubAssign
{
    fn of(v: c64) -> Self;
    fn to(self) -> c64;
}

impl Cx for c64 {
    fn of(v: c64) -> Self {
        v
    }
    fn to(self) -> c64 {
        self
    }
}

impl Cx for c32 {
    fn of(v: c64) -> Self {
        c32::new(v.re as f32, v.im as f32)
    }
    fn to(self) -> c64 {
        c64::new(self.re as f64, self.im as f64)
    }
}

/// Unknowns a pivot block.
const NB: usize = 32;
/// Columns a tile of a front's update.
const TILE: usize = 96;
/// Complex multiplications under which work stays on one thread.
const GRAIN: f64 = 2e6;

/// A front: a run of columns with the same rows below.
struct Node {
    /// Its columns (in the factor's order), and the first of its subtree's.
    first: usize,
    nc: usize,
    lo: usize,
    /// The rows below its columns, and where each lies in the parent's
    /// front.
    rows: Vec<u32>,
    rel: Vec<u32>,
    kids: Vec<usize>,
    /// Multiplications, and entries kept, of the subtree.
    work: f64,
    size: f64,
}

/// What is kept of a factored front.
struct Kept<T> {
    /// Its columns of L (nothing on the D blocks).
    l: Vec<T>,
    /// The D blocks' inverses, one after another. Always in double
    /// precision, as is every product with them: a block can be close to
    /// singular (the gradient fields), and rounded inverses then cost all
    /// the digits of single precision (GMRES 77 steps, not 4).
    d: Vec<c64>,
}

pub(crate) struct SymFactor<T: Cx> {
    n: usize,
    /// The unknown each column is.
    perm: Vec<usize>,
    nodes: Vec<Node>,
    roots: Vec<usize>,
    l: Vec<OnceLock<Kept<T>>>,
}

fn zero<T: Cx>() -> T {
    T::of(c64::new(0.0, 0.0))
}

/// C += alpha A Bᵀ on column-major slices: C is m x n, A m x k, B n x k,
/// each with its own column stride.
#[allow(clippy::too_many_arguments)]
fn add_abt<T: Cx>(
    c: &mut [T],
    ldc: usize,
    (m, n, k): (usize, usize, usize),
    a: &[T],
    lda: usize,
    b: &[T],
    ldb: usize,
    alpha: f64,
) {
    if m == 0 || n == 0 || k == 0 {
        return;
    }
    faer::linalg::matmul::matmul(
        faer::MatMut::from_column_major_slice_with_stride_mut(c, m, n, ldc),
        Accum::Add,
        faer::MatRef::from_column_major_slice_with_stride(a, m, k, lda),
        faer::MatRef::from_column_major_slice_with_stride(b, n, k, ldb).transpose(),
        T::of(c64::new(alpha, 0.0)),
        Par::Seq,
    );
}

/// C += alpha op(A) B, op the transpose when `tr`: C is m x k, B l x k.
#[allow(clippy::too_many_arguments)]
fn add_ab<T: Cx>(
    c: &mut [T],
    ldc: usize,
    (m, l, k): (usize, usize, usize),
    a: &[T],
    lda: usize,
    tr: bool,
    b: &[T],
    ldb: usize,
    alpha: f64,
) {
    if m == 0 || l == 0 || k == 0 {
        return;
    }
    let a = if tr {
        faer::MatRef::from_column_major_slice_with_stride(a, l, m, lda).transpose()
    } else {
        faer::MatRef::from_column_major_slice_with_stride(a, m, l, lda)
    };
    faer::linalg::matmul::matmul(
        faer::MatMut::from_column_major_slice_with_stride_mut(c, m, k, ldc),
        Accum::Add,
        a,
        faer::MatRef::from_column_major_slice_with_stride(b, l, k, ldb),
        T::of(c64::new(alpha, 0.0)),
        Par::Seq,
    );
}

/// The lower part of C -= L Xᵀ, tile by tile: C is n x n in a slice whose
/// columns are `ldc` long and start at its diagonal block's top row; L and
/// X have that row as their `off`-th.
#[allow(clippy::too_many_arguments)]
fn sub_lower<T: Cx>(
    c: &mut [T],
    ldc: usize,
    (rows, cols, k): (usize, usize, usize),
    l: &[T],
    ldl: usize,
    x: &[T],
    ldx: usize,
) {
    if rows == 0 || cols == 0 || k == 0 {
        return;
    }
    let tile = |(t, c): (usize, &mut [T])| {
        let at = t * TILE;
        let w = TILE.min(cols - at);
        let size = (rows - at, w, k);
        add_abt(&mut c[at..], ldc, size, &l[at..], ldl, &x[at..], ldx, -1.0);
    };
    let c = &mut c[..(cols - 1) * ldc + rows];
    if rows as f64 * cols as f64 * k as f64 > GRAIN {
        c.par_chunks_mut(TILE * ldc).enumerate().for_each(tile);
    } else {
        c.chunks_mut(TILE * ldc).enumerate().for_each(tile);
    }
}

/// How a factor too big for the free memory is refused.
pub(crate) const NO_ROOM: &str = "not enough memory";

impl<T: Cx> SymFactor<T> {
    /// Factors the matrix with rows `ptr`, `col` (both triangles) and
    /// values `val`, taking the unknowns in about the order `order` (new
    /// -> old) gives.
    pub(crate) fn new(
        ptr: &[usize],
        col: &[u32],
        val: &[T],
        order: &[usize],
    ) -> Result<SymFactor<T>, String> {
        let t0 = std::time::Instant::now();
        let mut f = Self::symbolic(ptr, col, order);
        let t1 = t0.elapsed().as_secs_f64();
        // Refused here rather than killed by the system half way: at the
        // top of the tree the last fronts stand beside most of the factor.
        let size: f64 = f.roots.iter().map(|&r| f.nodes[r].size).sum();
        let need = 1.1 * size * std::mem::size_of::<T>() as f64;
        // Double precision, which has another way out (`sym_solve`), leaves
        // some: a limit on the process can lie below what the machine has
        // free, and one that just fitted was killed.
        let part = if std::mem::size_of::<T>() > 8 {
            0.75
        } else {
            1.0
        };
        let full = |b: &u64| part * (*b as f64) < need;
        if crate::fem3d::free_memory().is_some_and(|b| full(&b)) {
            crate::fem3d::give_back();
        }
        if let Some(free) = crate::fem3d::free_memory().filter(full) {
            return Err(format!(
                "{NO_ROOM}: the matrix's factor needs about {:.1} GB, {:.1} GB are free; \
                 lower the unknowns",
                need * 1e-9,
                free as f64 * 1e-9
            ));
        }
        let mut place = vec![0u32; f.n];
        for (k, &o) in f.perm.iter().enumerate() {
            place[o] = k as u32;
        }
        f.l = (0..f.nodes.len()).map(|_| OnceLock::new()).collect();
        let a = Entries {
            ptr,
            col,
            val,
            place: &place,
        };
        (f.roots.par_iter()).try_for_each(|&r| f.front(r, &a).map(|_| ()))?;
        if std::env::var_os("TRACE_FEM_TIME").is_some() {
            let work: f64 = f.roots.iter().map(|&r| f.nodes[r].work).sum();
            eprintln!(
                "  factor: {} unknowns, matrix {} entries, factor {:.2} GB, {} fronts, {:.1} G products; symbolic {t1:.2} s, numeric {:.2} s",
                f.n,
                val.len(),
                size * std::mem::size_of::<T>() as f64 * 1e-9,
                f.nodes.len(),
                work * 1e-9,
                t0.elapsed().as_secs_f64() - t1,
            );
        }
        Ok(f)
    }

    /// What a factor would hold (entries) and cost (products), unmade.
    pub(crate) fn cost(ptr: &[usize], col: &[u32], order: &[usize]) -> [f64; 2] {
        let f = Self::symbolic(ptr, col, order);
        let sum = |of: fn(&Node) -> f64| f.roots.iter().map(|&r| of(&f.nodes[r])).sum::<f64>();
        [sum(|k| k.size), sum(|k| k.work)]
    }

    /// The fronts: which columns go together, their rows, the tree.
    fn symbolic(ptr: &[usize], col: &[u32], order: &[usize]) -> SymFactor<T> {
        const NONE: usize = usize::MAX;
        let n = ptr.len() - 1;
        let mut place = vec![0usize; n];
        for (k, &o) in order.iter().enumerate() {
            place[o] = k;
        }
        // The elimination tree (Liu).
        let mut parent = vec![NONE; n];
        let mut up = vec![NONE; n];
        for (i, &r) in order.iter().enumerate() {
            for &c in &col[ptr[r]..ptr[r + 1]] {
                let mut j = place[c as usize];
                while j < i {
                    let next = std::mem::replace(&mut up[j], i);
                    if next == NONE {
                        parent[j] = i;
                        break;
                    }
                    j = next;
                }
            }
        }
        // Children before parents, each subtree in one run.
        let mut head = vec![NONE; n];
        let mut next = vec![NONE; n];
        let mut tops = Vec::new();
        for j in (0..n).rev() {
            if parent[j] == NONE {
                tops.push(j);
            } else {
                next[j] = std::mem::replace(&mut head[parent[j]], j);
            }
        }
        let mut post = Vec::with_capacity(n);
        let mut stack = tops;
        while let Some(&j) = stack.last() {
            if head[j] == NONE {
                post.push(j);
                stack.pop();
            } else {
                let c = std::mem::replace(&mut head[j], NONE);
                let from = stack.len();
                let mut c = c;
                while c != NONE {
                    stack.push(c);
                    c = next[c];
                }
                stack[from..].reverse();
            }
        }
        let mut now = vec![0usize; n];
        for (k, &j) in post.iter().enumerate() {
            now[j] = k;
        }
        let mut par = vec![NONE; n];
        for j in 0..n {
            if parent[j] != NONE {
                par[now[j]] = now[parent[j]];
            }
        }
        let perm: Vec<usize> = post.iter().map(|&j| order[j]).collect();
        for (k, &o) in perm.iter().enumerate() {
            place[o] = k;
        }
        // Entries in each column of L, the diagonal with them.
        let mut cnt = vec![1usize; n];
        let mut mark = vec![NONE; n];
        for i in 0..n {
            mark[i] = i;
            let r = perm[i];
            for &c in &col[ptr[r]..ptr[r + 1]] {
                let mut j = place[c as usize];
                while j < i && mark[j] != i {
                    cnt[j] += 1;
                    mark[j] = i;
                    j = par[j];
                }
            }
        }
        // Columns with the same rows below go together; then a front joins
        // its parent where few zeros are kept for it: (first, columns,
        // rows, true entries).
        let area = |nc: usize, m: usize| (nc * m - nc * (nc - 1) / 2) as f64;
        let mut runs: Vec<(usize, usize, usize, f64)> = Vec::new();
        let mut j = 0;
        while j < n {
            let first = j;
            j += 1;
            while j < n && par[j - 1] == j && cnt[j - 1] == cnt[j] + 1 {
                j += 1;
            }
            let mut s = (first, j - first, cnt[first], 0.0);
            s.3 = area(s.1, s.2);
            while let Some(&(cf, cn, _, cz)) = runs.last() {
                let p = par[cf + cn - 1];
                if cf + cn != s.0 || p < s.0 || p >= s.0 + s.1 {
                    break;
                }
                let (nc, m) = (cn + s.1, cn + s.2);
                let (all, real) = (area(nc, m), cz + s.3);
                let waste = 1.0 - real / all;
                if !(nc <= 8
                    || waste < 0.05
                    || (nc <= 32 && waste < 0.3)
                    || (nc <= 64 && waste < 0.12))
                {
                    break;
                }
                s = (cf, nc, m, real);
                runs.pop();
            }
            runs.push(s);
        }
        // Rows of each front, its place in the tree.
        let mut of = vec![0usize; n];
        for (s, r) in runs.iter().enumerate() {
            of[r.0..r.0 + r.1].fill(s);
        }
        let mut nodes: Vec<Node> = Vec::with_capacity(runs.len());
        let mut roots = Vec::new();
        let mut kids: Vec<Vec<usize>> = vec![Vec::new(); runs.len()];
        mark.fill(NONE);
        for (s, &(first, nc, _, _)) in runs.iter().enumerate() {
            let end = first + nc;
            let mut rows: Vec<u32> = Vec::new();
            let mut add = |i: usize| {
                if i >= end && mark[i] != s {
                    mark[i] = s;
                    rows.push(i as u32);
                }
            };
            for &r in &perm[first..end] {
                (col[ptr[r]..ptr[r + 1]].iter()).for_each(|&c| add(place[c as usize]));
            }
            let own = std::mem::take(&mut kids[s]);
            for &k in &own {
                nodes[k].rows.iter().for_each(|&i| add(i as usize));
            }
            rows.sort_unstable();
            for &k in &own {
                let mut at = 0;
                let rel = (nodes[k].rows.iter())
                    .map(|&i| {
                        if (i as usize) < end {
                            return i - first as u32;
                        }
                        while rows[at] != i {
                            at += 1;
                        }
                        (nc + at) as u32
                    })
                    .collect();
                nodes[k].rel = rel;
            }
            let (c, m) = (nc as f64, (nc + rows.len()) as f64);
            let sum = |of: fn(&Node) -> f64| own.iter().map(|&k| of(&nodes[k])).sum::<f64>();
            let work = sum(|k| k.work) + c * m * m / 2.0;
            let size = sum(|k| k.size) + c * m;
            match rows.first() {
                Some(&r) => kids[of[r as usize]].push(s),
                None => roots.push(s),
            }
            nodes.push(Node {
                first,
                nc,
                lo: own.first().map_or(first, |&k| nodes[k].lo),
                rows,
                rel: Vec::new(),
                kids: own,
                work,
                size,
            });
        }
        SymFactor {
            n,
            perm,
            nodes,
            roots,
            l: Vec::new(),
        }
    }

    /// Factors front `s` after its subtree; gives what it adds to its
    /// parent's front (the lower part, a column after another).
    fn front(&self, s: usize, a: &Entries<T>) -> Result<Vec<T>, String> {
        let node = &self.nodes[s];
        let (nc, nu) = (node.nc, node.rows.len());
        let m = nc + nu;
        let below: Vec<Vec<T>> = if node.work > GRAIN && node.kids.len() > 1 {
            (node.kids.par_iter())
                .map(|&k| self.front(k, a))
                .collect::<Result<_, _>>()?
        } else {
            (node.kids.iter())
                .map(|&k| self.front(k, a))
                .collect::<Result<_, _>>()?
        };
        let room = |len: usize| -> Result<Vec<T>, String> {
            let mut v = Vec::new();
            v.try_reserve_exact(len).map_err(|_| {
                let all: f64 = self.roots.iter().map(|&r| self.nodes[r].size).sum();
                format!(
                    "out of memory: the factor needs {:.1} GB",
                    all * std::mem::size_of::<T>() as f64 * 1e-9
                )
            })?;
            v.resize(len, zero());
            Ok(v)
        };
        let mut p = room(m * nc)?;
        let mut u = room(nu * nu)?;
        let end = node.first + nc;
        for (j, &r) in self.perm[node.first..end].iter().enumerate() {
            for q in a.ptr[r]..a.ptr[r + 1] {
                let i = a.place[a.col[q] as usize] as usize;
                if i >= node.first + j {
                    let at = if i < end {
                        i - node.first
                    } else {
                        nc + node.rows.binary_search(&(i as u32)).unwrap()
                    };
                    p[at + j * m] += a.val[q];
                }
            }
        }
        for (&k, uk) in node.kids.iter().zip(below) {
            let rel = &self.nodes[k].rel;
            let nk = rel.len();
            for (b, &c) in rel.iter().enumerate() {
                let c = c as usize;
                let from = &uk[b * nk + b..(b + 1) * nk];
                let to = if c < nc {
                    &mut p[c * m..(c + 1) * m]
                } else {
                    // Rows from nc on: shifted by the pivot rows.
                    &mut u[(c - nc) * nu..(c - nc + 1) * nu]
                };
                let skip = if c < nc { 0 } else { nc };
                for (v, &i) in from.iter().zip(&rel[b..]) {
                    to[i as usize - skip] += *v;
                }
            }
        }
        // The rows below, before each block's D is divided out.
        let mut w = room(nu * nc)?;
        let mut x: Vec<T> = Vec::new();
        let mut dinv: Vec<c64> = Vec::new();
        for k in (0..nc).step_by(NB) {
            let b = NB.min(nc - k);
            let e = k + b;
            let d =
                faer::Mat::<c64>::from_fn(b, b, |i, j| p[k + i.max(j) + (k + i.min(j)) * m].to());
            let mut di = faer::Mat::<c64>::identity(b, b);
            d.partial_piv_lu().solve_in_place(di.as_mut());
            let di: Vec<c64> = (0..b * b).map(|q| di[(q % b, q / b)]).collect();
            let r = m - e;
            x.clear();
            x.resize(r * b, zero());
            let (done, rest) = p.split_at_mut(e * m);
            for j in 0..b {
                let c = &done[(k + j) * m + e..(k + j + 1) * m];
                x[j * r..(j + 1) * r].copy_from_slice(c);
                w[(k + j) * nu..(k + j + 1) * nu].copy_from_slice(&c[nc - e..]);
            }
            // L = X D⁻¹ (D⁻¹ is symmetric), some rows at a time.
            let part = |x: &[T], lo: usize, hi: usize| -> Vec<c64> {
                let h = hi - lo;
                let x: Vec<c64> = (0..b)
                    .flat_map(|j| x[j * r + lo..j * r + hi].iter().map(|v| v.to()))
                    .collect();
                let mut l = vec![c64::new(0.0, 0.0); h * b];
                add_abt(&mut l, h, (h, b, b), &x, h, &di, b, 1.0);
                l
            };
            const ROWS: usize = 256;
            let at: Vec<usize> = (0..r).step_by(ROWS).collect();
            let of = |&lo: &usize| part(&x, lo, (lo + ROWS).min(r));
            let parts: Vec<Vec<c64>> = if (r * b * b) as f64 > GRAIN {
                at.par_iter().map(of).collect()
            } else {
                at.iter().map(of).collect()
            };
            for (&lo, l) in at.iter().zip(&parts) {
                let h = l.len() / b;
                for (j, l) in l.chunks_exact(h).enumerate() {
                    let c = &mut done[(k + j) * m + e + lo..][..h];
                    c.iter_mut().zip(l).for_each(|(c, l)| *c = T::of(*l));
                }
            }
            dinv.extend(di);
            if r == 0 {
                continue;
            }
            if e < nc {
                sub_lower(
                    &mut rest[e..],
                    m,
                    (r, nc - e, b),
                    &done[k * m + e..],
                    m,
                    &x,
                    r,
                );
            }
        }
        if nu > 0 {
            sub_lower(&mut u, nu, (nu, nu, nc), &p[nc..], m, &w, nu);
        }
        let _ = self.l[s].set(Kept { l: p, d: dinv });
        Ok(u)
    }

    /// Solves for each column of `x` in place.
    pub(crate) fn solve(&self, x: &mut faer::Mat<c64>) {
        let k = x.ncols();
        if self.n == 0 || k == 0 {
            return;
        }
        let mut y: Vec<T> = Vec::with_capacity(self.n * k);
        for &o in &self.perm {
            y.extend((0..k).map(|c| T::of(x[(o, c)])));
        }
        for &r in &self.roots {
            let node = &self.nodes[r];
            let own = &mut y[node.lo * k..(node.first + node.nc) * k];
            self.down(r, own, k);
            self.back(r, own, k, &[], 0);
        }
        for (i, &o) in self.perm.iter().enumerate() {
            for c in 0..k {
                x[(o, c)] = y[i * k + c].to();
            }
        }
    }

    /// Runs `f` for each child of `node` with its part of `x` (the rows of
    /// the node's subtree, `k` columns side by side), and gives the node's
    /// own part.
    fn each_kid<'x, R: Send>(
        &self,
        node: &Node,
        x: &'x mut [T],
        k: usize,
        f: impl Fn(usize, &mut [T]) -> R + Sync,
    ) -> (Vec<R>, &'x mut [T]) {
        let mut parts = Vec::with_capacity(node.kids.len());
        let mut left = x;
        for &c in &node.kids {
            let kid = &self.nodes[c];
            let (part, more) = left.split_at_mut((kid.first + kid.nc - kid.lo) * k);
            parts.push((c, part));
            left = more;
        }
        let out = if parts.len() > 1 && node.size * k as f64 > 3e5 {
            parts.into_par_iter().map(|(c, p)| f(c, p)).collect()
        } else {
            parts.into_iter().map(|(c, p)| f(c, p)).collect()
        };
        (out, left)
    }

    /// The forward half: `x` becomes L⁻¹ x on the subtree's rows; gives
    /// what is to be added to the rows above.
    fn down(&self, s: usize, x: &mut [T], k: usize) -> Vec<T> {
        let node = &self.nodes[s];
        let (nc, m) = (node.nc, node.nc + node.rows.len());
        let kept = self.l[s].get().expect("factored");
        let l = &kept.l;
        let (kids, own) = self.each_kid(node, x, k, |c, p| self.down(c, p, k));
        let mut f = vec![zero::<T>(); m * k];
        for c in 0..k {
            for i in 0..nc {
                f[i + c * m] = own[i * k + c];
            }
        }
        for (&c, v) in node.kids.iter().zip(&kids) {
            let rel = &self.nodes[c].rel;
            for (j, v) in v.chunks_exact(rel.len().max(1)).enumerate() {
                for (&i, v) in rel.iter().zip(v) {
                    f[i as usize + j * m] += *v;
                }
            }
        }
        drop(kids);
        let mut y: Vec<T> = Vec::with_capacity(NB * k);
        for at in (0..nc).step_by(NB) {
            let b = NB.min(nc - at);
            let e = at + b;
            y.clear();
            for c in 0..k {
                y.extend_from_slice(&f[at + c * m..e + c * m]);
            }
            if e < m {
                add_ab(
                    &mut f[e..],
                    m,
                    (m - e, b, k),
                    &l[at * m + e..],
                    m,
                    false,
                    &y,
                    b,
                    -1.0,
                );
            }
        }
        for c in 0..k {
            for i in 0..nc {
                own[i * k + c] = f[i + c * m];
            }
        }
        (0..k)
            .flat_map(|c| f[nc + c * m..(c + 1) * m].iter().copied())
            .collect()
    }

    /// The other half: D and Lᵀ, from the parent's solved front `above`
    /// (`ma` rows) down the subtree.
    fn back(&self, s: usize, x: &mut [T], k: usize, above: &[T], ma: usize) {
        let node = &self.nodes[s];
        let (nc, m) = (node.nc, node.nc + node.rows.len());
        let kept = self.l[s].get().expect("factored");
        let l = &kept.l;
        let mut f = vec![zero::<T>(); m * k];
        let from = x.len() - nc * k;
        let own = &mut x[from..];
        for c in 0..k {
            for i in 0..nc {
                f[i + c * m] = own[i * k + c];
            }
            for (i, &r) in node.rel.iter().enumerate() {
                f[nc + i + c * m] = above[r as usize + c * ma];
            }
        }
        for at in (0..nc).step_by(NB).rev() {
            let b = NB.min(nc - at);
            let e = at + b;
            // The D blocks before this one are full ones.
            let d = &kept.d[at * NB..at * NB + b * b];
            let y: Vec<c64> = (0..k)
                .flat_map(|c| f[at + c * m..e + c * m].iter().map(|v| v.to()))
                .collect();
            let mut z = vec![c64::new(0.0, 0.0); b * k];
            add_ab(&mut z, b, (b, b, k), d, b, false, &y, b, 1.0);
            let mut z: Vec<T> = z.into_iter().map(T::of).collect();
            if e < m {
                add_ab(
                    &mut z,
                    b,
                    (b, m - e, k),
                    &l[at * m + e..],
                    m,
                    true,
                    &f[e..],
                    m,
                    -1.0,
                );
            }
            for c in 0..k {
                f[at + c * m..e + c * m].copy_from_slice(&z[c * b..(c + 1) * b]);
            }
        }
        for c in 0..k {
            for i in 0..nc {
                own[i * k + c] = f[i + c * m];
            }
        }
        self.each_kid(node, x, k, |c, p| self.back(c, p, k, &f, m));
    }
}

/// Makes a separator smaller (Fiduccia and Mattheyses' moves): `side` has
/// 0 and 1 for the two halves of `nodes`, 2 for the separator between
/// them, 3 for unknowns outside. A separator node moves into one half, its
/// neighbours in the other half take its place; the best moves first, some
/// bad ones allowed on the way, then back to the smallest seen. Neither
/// half grows past 60% of the nodes.
pub(crate) fn thin_separator(ptr: &[usize], col: &[u32], nodes: &[u32], side: &mut [u8]) {
    use std::collections::{BinaryHeap, HashMap};
    let near = |v: u32| col[ptr[v as usize]..ptr[v as usize + 1]].iter().copied();
    let most = nodes.len() * 3 / 5;
    let mut size = [0usize; 3];
    for &v in nodes {
        size[side[v as usize] as usize] += 1;
    }
    for _ in 0..6 {
        let start = size[2];
        // For each separator node, its neighbours in either half.
        let mut touch: HashMap<u32, [i32; 2]> = HashMap::new();
        let mut heap: BinaryHeap<(i32, u32, u8)> = BinaryHeap::new();
        let count = |v: u32, side: &[u8]| {
            let mut t = [0i32; 2];
            for w in near(v) {
                if let Some(t) = t.get_mut(side[w as usize] as usize) {
                    *t += 1;
                }
            }
            t
        };
        for &v in nodes.iter().filter(|&&v| side[v as usize] == 2) {
            let t = count(v, side);
            touch.insert(v, t);
            heap.push((1 - t[1], v, 0));
            heap.push((1 - t[0], v, 1));
        }
        let mut moved: HashMap<u32, ()> = HashMap::new();
        // What each step changed: (node, side before).
        let mut log: Vec<(u32, u8)> = Vec::new();
        let (mut best, mut best_at, mut best_size) = (size[2], 0, size);
        let mut bad = 0;
        while let Some((gain, v, to)) = heap.pop() {
            let from = 1 - to;
            if side[v as usize] != 2
                || moved.contains_key(&v)
                || 1 - touch[&v][from as usize] != gain
                || size[to as usize] + 1 > most
            {
                continue;
            }
            moved.insert(v, ());
            side[v as usize] = to;
            size[2] -= 1;
            size[to as usize] += 1;
            log.push((v, 2));
            let mut pulled = Vec::new();
            for w in near(v) {
                match side[w as usize] {
                    2 => {
                        let Some(t) = touch.get_mut(&w) else { continue };
                        t[to as usize] += 1;
                        heap.push((1 - t[to as usize], w, from));
                    }
                    s if s == from => pulled.push(w),
                    _ => {}
                }
            }
            for w in pulled {
                side[w as usize] = 2;
                size[from as usize] -= 1;
                size[2] += 1;
                log.push((w, from));
                let t = count(w, side);
                touch.insert(w, t);
                heap.push((1 - t[1], w, 0));
                heap.push((1 - t[0], w, 1));
                for q in near(w).filter(|&q| q != w) {
                    if side[q as usize] == 2 {
                        if let Some(t) = touch.get_mut(&q) {
                            t[from as usize] -= 1;
                            heap.push((1 - t[from as usize], q, to));
                        }
                    }
                }
            }
            if size[2] < best {
                (best, best_at, best_size) = (size[2], log.len(), size);
                bad = 0;
            } else {
                bad += 1;
                if bad > 300 {
                    break;
                }
            }
        }
        for &(v, was) in log[best_at..].iter().rev() {
            side[v as usize] = was;
        }
        size = best_size;
        if best == start {
            break;
        }
    }
}

/// The matrix to factor, by rows, and each unknown's column in the factor.
struct Entries<'a, T> {
    ptr: &'a [usize],
    col: &'a [u32],
    val: &'a [T],
    place: &'a [u32],
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slanted, thick cut through a grid comes down to one line, and
    /// still separates.
    #[test]
    fn a_thick_separator_gets_thin() {
        let (a, b) = (40usize, 10usize);
        let (mut ptr, mut col) = (vec![0usize], Vec::new());
        for r in 0..a * b {
            let (i, j) = ((r % a) as i64, (r / a) as i64);
            for (x, y) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (x, y) = (i + x, j + y);
                if (0..a as i64).contains(&x) && (0..b as i64).contains(&y) {
                    col.push((x + y * a as i64) as u32);
                }
            }
            ptr.push(col.len());
        }
        let nodes: Vec<u32> = (0..(a * b) as u32).collect();
        let mut side: Vec<u8> = (0..a * b)
            .map(|r| match (r % a + r / a) as i64 {
                k if k < 22 => 0,
                k if k > 24 => 1,
                _ => 2,
            })
            .collect();
        thin_separator(&ptr, &col, &nodes, &mut side);
        assert_eq!(side.iter().filter(|&&s| s == 2).count(), b);
        for r in 0..a * b {
            for &c in &col[ptr[r]..ptr[r + 1]] {
                assert_ne!((side[r], side[c as usize]), (0, 1));
            }
        }
        let zero = side.iter().filter(|&&s| s == 0).count();
        assert!(
            (a * b * 2 / 5 - b..=a * b * 3 / 5).contains(&zero),
            "{zero}"
        );
    }

    /// A 3D grid's 7-point operator less k², with losses and one weak
    /// diagonal, in its own order: solved to round-off, several columns at
    /// once.
    #[test]
    fn solves_an_indefinite_grid() {
        let (a, b, c) = (13usize, 11usize, 9usize);
        let n = a * b * c + 1;
        let (mut ptr, mut col, mut val) = (vec![0usize], Vec::new(), Vec::new());
        for r in 0..n - 1 {
            let (i, j, k) = (r % a, r / a % b, r / a / b);
            let mut row = vec![(r, c64::new(6.0 - 2.3, 0.05 + 0.01 * (r % 5) as f64))];
            let mut link = |on: bool, q: usize| {
                if on {
                    let w = 1.0 + 0.1 * ((r + q) % 7) as f64;
                    row.push((q, c64::new(-w, 0.02 * w)));
                }
            };
            link(i > 0, r.wrapping_sub(1));
            link(i + 1 < a, r + 1);
            link(j > 0, r.wrapping_sub(a));
            link(j + 1 < b, r + a);
            link(k > 0, r.wrapping_sub(a * b));
            link(k + 1 < c, r + a * b);
            if r == 5 {
                row[0].1 = c64::new(0.0, 0.0);
            }
            row.sort_by_key(|e| e.0);
            for (q, v) in row {
                col.push(q as u32);
                val.push(v);
            }
            ptr.push(col.len());
        }
        // An unknown on its own.
        col.push(n as u32 - 1);
        val.push(c64::new(2.0, 1.0));
        ptr.push(col.len());
        let order: Vec<usize> = (0..n).map(|k| (k * 11 + 3) % n).collect();
        let want = faer::Mat::<c64>::from_fn(n, 3, |r, q| {
            c64::new((r % 11) as f64 - 4.0, (r % 3 + q) as f64)
        });
        let mut x = faer::Mat::<c64>::zeros(n, 3);
        for r in 0..n {
            for p in ptr[r]..ptr[r + 1] {
                for q in 0..3 {
                    x[(r, q)] += val[p] * want[(col[p] as usize, q)];
                }
            }
        }
        let mut y = x.clone();
        SymFactor::<c64>::new(&ptr, &col, &val, &order)
            .unwrap()
            .solve(&mut x);
        let half: Vec<c32> = val.iter().map(|&v| c32::of(v)).collect();
        SymFactor::<c32>::new(&ptr, &col, &half, &order)
            .unwrap()
            .solve(&mut y);
        for q in 0..3 {
            for r in 0..n {
                assert!((x[(r, q)] - want[(r, q)]).norm() < 1e-9, "{r} {q}");
                assert!((y[(r, q)] - want[(r, q)]).norm() < 2e-2, "{r} {q}");
            }
        }
    }
}
