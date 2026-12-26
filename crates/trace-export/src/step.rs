//! STEP export (ISO 10303, AP214, millimetres) for mechanical CAD: the board
//! as a solid with its outline, cut-outs and drilled holes, and each part as
//! a box sized from its pads, all in one assembly with the parts named by
//! designator. Parts with 3D bodies are written as those instead: extruded
//! bodies as prisms, and STEP models with their own exact faces (`graft`; as
//! facets, one solid per colour, where their file cannot be taken over),
//! each model written once and placed per part.
//! Board bottom face at z = 0. Plated runs of the edge are
//! thin copper solids just outside the outline, the board's full height,
//! with their bare band on the top and bottom faces.

#[path = "step_graft.rs"]
mod graft;

use std::fmt::Write;
use trace_core::body::{part_bodies, PartBody};
use trace_core::{Board, Point};

#[derive(Clone, Debug)]
pub struct StepOptions {
    /// Include the parts as boxes.
    pub parts: bool,
    /// Drill the via holes too (thousands of small holes make a heavy model).
    pub vias: bool,
    /// Leave out holes smaller than this (mm).
    pub min_hole: f64,
    /// Write the parts' own 3D bodies where they have them (else boxes).
    pub models: bool,
}

/// A part model's triangles in its own frame (mm), with a colour per
/// vertex (empty for grey).
#[derive(Clone, Copy, Debug)]
pub struct PartModel<'a> {
    pub positions: &'a [[f32; 3]],
    pub indices: &'a [u32],
    pub colors: &'a [[u8; 3]],
}

impl Default for StepOptions {
    fn default() -> Self {
        StepOptions {
            parts: true,
            vias: false,
            min_hole: 0.0,
            models: true,
        }
    }
}

/// What the export wrote.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepReport {
    pub holes: usize,
    /// Holes left out: they cross the board edge, a cut-out or another hole.
    pub skipped: usize,
    pub cutouts: usize,
    pub parts: usize,
    /// Parts written with their own 3D bodies (models or extrusions).
    pub modelled: usize,
    /// Plated runs of the board's edge written as copper solids.
    pub plated: usize,
    /// Bond wires written as gold tubes.
    pub bonds: usize,
    /// Copper coins written as solids.
    pub coins: usize,
    /// The enclosure written (floor, walls and lid).
    pub enclosure: bool,
    pub thickness: f64,
}

/// Thickness of edge plating, mm (as the 3D view draws it).
const EDGE_PLATING: f64 = 0.025;

/// Thickness of the plating's band on the faces, mm (1 oz copper).
const CU: f64 = 0.035;

/// The unit normal pointing out of the board from the run a-b of its
/// outline (`None` when the run is not on the outline or has no length).
fn outward(outline: &[[f64; 2]], a: [f64; 2], b: [f64; 2]) -> Option<[f64; 2]> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx.hypot(dy);
    if l < 1e-6 {
        return None;
    }
    let n = outline.len();
    let along = (0..n).find_map(|i| {
        let (p, q) = (outline[i], outline[(i + 1) % n]);
        (seg_dist(a, p, q) < 1e-3 && seg_dist(b, p, q) < 1e-3)
            .then(|| ((q[0] - p[0]) * dx + (q[1] - p[1]) * dy).signum())
    })?;
    // Anticlockwise outlines have the board on the left of each run.
    let k = area2(outline).signum() * along / l;
    Some([dy * k, -dx * k])
}

/// An entity writer: each call adds `#n=...;` and gives back n.
struct W {
    out: String,
    n: usize,
}

fn f(v: f64) -> String {
    let v = if v.abs() < 5e-10 { 0.0 } else { v };
    let s = format!("{v:.6}");
    s.trim_end_matches('0').to_string()
}

/// A STEP string: apostrophes doubled, non-ASCII dropped.
fn text(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii() && !c.is_ascii_control())
        .collect::<String>()
        .replace('\\', "\\\\")
        .replace('\'', "''")
}

impl W {
    fn add(&mut self, e: impl AsRef<str>) -> usize {
        self.n += 1;
        let _ = writeln!(self.out, "#{}={};", self.n, e.as_ref());
        self.n
    }
    fn pt(&mut self, p: [f64; 3]) -> usize {
        self.add(format!(
            "CARTESIAN_POINT('',({},{},{}))",
            f(p[0]),
            f(p[1]),
            f(p[2])
        ))
    }
    fn dir(&mut self, d: [f64; 3]) -> usize {
        self.add(format!(
            "DIRECTION('',({},{},{}))",
            f(d[0]),
            f(d[1]),
            f(d[2])
        ))
    }
    fn axis(&mut self, o: [f64; 3], z: [f64; 3], x: [f64; 3]) -> usize {
        let (p, a, b) = (self.pt(o), self.dir(z), self.dir(x));
        self.add(format!("AXIS2_PLACEMENT_3D('',#{p},#{a},#{b})"))
    }
    fn vertex(&mut self, p: [f64; 3]) -> usize {
        let c = self.pt(p);
        self.add(format!("VERTEX_POINT('',#{c})"))
    }
    fn line_edge(&mut self, a: (usize, [f64; 3]), b: (usize, [f64; 3])) -> usize {
        let d = [b.1[0] - a.1[0], b.1[1] - a.1[1], b.1[2] - a.1[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-12);
        let p = self.pt(a.1);
        let dir = self.dir([d[0] / len, d[1] / len, d[2] / len]);
        let v = self.add(format!("VECTOR('',#{dir},1.)"));
        let l = self.add(format!("LINE('',#{p},#{v})"));
        self.add(format!("EDGE_CURVE('',#{},#{},#{l},.T.)", a.0, b.0))
    }
    fn face(&mut self, surface: usize, sense: bool, loops: &[(Vec<(usize, bool)>, bool)]) -> usize {
        let mut bounds = Vec::new();
        for (i, (edges, _)) in loops.iter().enumerate() {
            let oes: Vec<String> = edges
                .iter()
                .map(|&(e, s)| {
                    let id = self.add(format!(
                        "ORIENTED_EDGE('',*,*,#{e},{})",
                        if s { ".T." } else { ".F." }
                    ));
                    format!("#{id}")
                })
                .collect();
            let lp = self.add(format!("EDGE_LOOP('',({}))", oes.join(",")));
            let kind = if i == 0 {
                "FACE_OUTER_BOUND"
            } else {
                "FACE_BOUND"
            };
            bounds.push(format!("#{}", self.add(format!("{kind}('',#{lp},.T.)"))));
        }
        self.add(format!(
            "ADVANCED_FACE('',({}),#{surface},{})",
            bounds.join(","),
            if sense { ".T." } else { ".F." }
        ))
    }
    fn plane(&mut self, o: [f64; 3], n: [f64; 3], x: [f64; 3]) -> usize {
        let a = self.axis(o, n, x);
        self.add(format!("PLANE('',#{a})"))
    }
}

/// A ring of the board: a polygon (outline or cut-out) or a round hole.
enum Ring {
    Poly(Vec<[f64; 2]>),
    Circle([f64; 2], f64),
}

/// An inner ring kept: centre, reach, and the polygon of a cut-out.
type Kept = ([f64; 2], f64, Option<Vec<[f64; 2]>>);

/// Twice the signed area (counter-clockwise positive).
fn area2(v: &[[f64; 2]]) -> f64 {
    let n = v.len();
    (0..n)
        .map(|i| {
            let (a, b) = (v[i], v[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

fn ring_mm(pts: &[Point]) -> Vec<[f64; 2]> {
    let mut v: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for p in pts {
        let q = [p.x.mm(), p.y.mm()];
        if v.last()
            .is_none_or(|l| (l[0] - q[0]).hypot(l[1] - q[1]) > 1e-4)
        {
            v.push(q);
        }
    }
    while v.len() > 1 && (v[0][0] - v[v.len() - 1][0]).hypot(v[0][1] - v[v.len() - 1][1]) <= 1e-4 {
        v.pop();
    }
    v
}

fn inside(v: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut c = false;
    let n = v.len();
    for i in 0..n {
        let (a, b) = (v[i], v[(i + n - 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            c = !c;
        }
    }
    c
}

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx * dx + dy * dy;
    let t = if l > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
}

/// Distance from a point to a ring's edge.
fn edge_dist(v: &[[f64; 2]], p: [f64; 2]) -> f64 {
    let n = v.len();
    (0..n)
        .map(|i| seg_dist(p, v[i], v[(i + 1) % n]))
        .fold(f64::MAX, f64::min)
}

/// An obround slot as a polygon, counter-clockwise.
fn slot_ring(c: [f64; 2], d: f64, len: f64, deg: f64) -> Vec<[f64; 2]> {
    let r = d / 2.0;
    let a = ((len - d) / 2.0).max(0.0);
    let (s, co) = deg.to_radians().sin_cos();
    let mut v = Vec::new();
    for (cx, from) in [(a, -90.0f64), (-a, 90.0)] {
        for k in 0..=12 {
            let t = (from + 180.0 * k as f64 / 12.0).to_radians();
            let (u, w) = (cx + r * t.cos(), r * t.sin());
            v.push([c[0] + u * co - w * s, c[1] + u * s + w * co]);
        }
    }
    v
}

/// One prism solid: an outer ring (counter-clockwise) with inner rings,
/// from z0 to z1. Returns the MANIFOLD_SOLID_BREP.
fn prism(w: &mut W, name: &str, rings: &[Ring], z0: f64, z1: f64) -> usize {
    let mut top_loops: Vec<(Vec<(usize, bool)>, bool)> = Vec::new();
    let mut bot_loops: Vec<(Vec<(usize, bool)>, bool)> = Vec::new();
    let mut faces = Vec::new();
    for (ri, ring) in rings.iter().enumerate() {
        match ring {
            Ring::Poly(v0) => {
                // Outer rings run counter-clockwise, inner ones clockwise.
                let mut v = v0.clone();
                if (area2(&v) > 0.0) != (ri == 0) {
                    v.reverse();
                }
                let n = v.len();
                let vb: Vec<(usize, [f64; 3])> = v
                    .iter()
                    .map(|p| {
                        let q = [p[0], p[1], z0];
                        (w.vertex(q), q)
                    })
                    .collect();
                let vt: Vec<(usize, [f64; 3])> = v
                    .iter()
                    .map(|p| {
                        let q = [p[0], p[1], z1];
                        (w.vertex(q), q)
                    })
                    .collect();
                let eb: Vec<usize> = (0..n)
                    .map(|i| w.line_edge(vb[i], vb[(i + 1) % n]))
                    .collect();
                let et: Vec<usize> = (0..n)
                    .map(|i| w.line_edge(vt[i], vt[(i + 1) % n]))
                    .collect();
                let ev: Vec<usize> = (0..n).map(|i| w.line_edge(vb[i], vt[i])).collect();
                for i in 0..n {
                    let j = (i + 1) % n;
                    let (a, b) = (v[i], v[j]);
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let l = dx.hypot(dy).max(1e-12);
                    let pl = w.plane(
                        [a[0], a[1], z0],
                        [dy / l, -dx / l, 0.0],
                        [dx / l, dy / l, 0.0],
                    );
                    let fc = w.face(
                        pl,
                        true,
                        &[(
                            vec![(eb[i], true), (ev[j], true), (et[i], false), (ev[i], false)],
                            true,
                        )],
                    );
                    faces.push(fc);
                }
                top_loops.push((et.iter().map(|&e| (e, true)).collect(), true));
                bot_loops.push((eb.iter().rev().map(|&e| (e, false)).collect(), true));
            }
            Ring::Circle(c, r) => {
                let (pb, pt) = ([c[0] + r, c[1], z0], [c[0] + r, c[1], z1]);
                let (vb, vt) = (w.vertex(pb), w.vertex(pt));
                let circle = |w: &mut W, z: f64, v: usize| {
                    let a = w.axis([c[0], c[1], z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
                    let cc = w.add(format!("CIRCLE('',#{a},{})", f(*r)));
                    w.add(format!("EDGE_CURVE('',#{v},#{v},#{cc},.T.)"))
                };
                let cb = circle(w, z0, vb);
                let ct = circle(w, z1, vt);
                let seam = w.line_edge((vb, pb), (vt, pt));
                let ax = w.axis([c[0], c[1], z0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
                let cyl = w.add(format!("CYLINDRICAL_SURFACE('',#{ax},{})", f(*r)));
                let fc = w.face(
                    cyl,
                    false,
                    &[(
                        vec![(cb, false), (seam, true), (ct, true), (seam, false)],
                        true,
                    )],
                );
                faces.push(fc);
                top_loops.push((vec![(ct, false)], true));
                bot_loops.push((vec![(cb, true)], true));
            }
        }
    }
    let tp = w.plane([0.0, 0.0, z1], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let bp = w.plane([0.0, 0.0, z0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
    faces.push(w.face(tp, true, &top_loops));
    faces.push(w.face(bp, true, &bot_loops));
    let list: Vec<String> = faces.iter().map(|x| format!("#{x}")).collect();
    let shell = w.add(format!("CLOSED_SHELL('',({}))", list.join(",")));
    w.add(format!("MANIFOLD_SOLID_BREP('{}',#{shell})", text(name)))
}

/// A closed solid from triangles (outward by the right-hand rule), each a
/// planar face; edges are shared between the two faces that meet there.
fn mesh(w: &mut W, name: &str, pts: &[[f64; 3]], tris: &[[usize; 3]]) -> usize {
    let verts: Vec<(usize, [f64; 3])> = pts.iter().map(|&p| (w.vertex(p), p)).collect();
    let mut edges: std::collections::HashMap<(usize, usize), usize> = Default::default();
    let mut faces = Vec::new();
    for t in tris {
        let (a, b, c) = (pts[t[0]], pts[t[1]], pts[t[2]]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let (ln, lu) = (
            (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-15),
            (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt().max(1e-15),
        );
        let pl = w.plane(
            a,
            [n[0] / ln, n[1] / ln, n[2] / ln],
            [u[0] / lu, u[1] / lu, u[2] / lu],
        );
        let mut lp = Vec::new();
        for k in 0..3 {
            let (i, j) = (t[k], t[(k + 1) % 3]);
            let key = (i.min(j), i.max(j));
            let e = match edges.get(&key) {
                Some(&e) => e,
                None => {
                    let e = w.line_edge(verts[key.0], verts[key.1]);
                    edges.insert(key, e);
                    e
                }
            };
            lp.push((e, i < j));
        }
        faces.push(w.face(pl, true, &[(lp, true)]));
    }
    let list: Vec<String> = faces.iter().map(|x| format!("#{x}")).collect();
    let shell = w.add(format!("CLOSED_SHELL('',({}))", list.join(",")));
    w.add(format!("MANIFOLD_SOLID_BREP('{}',#{shell})", text(name)))
}

/// A round wire of diameter `d` along `path` (mm), `sides` facets round,
/// closed at both ends: points and triangles for `mesh`.
fn tube(path: &[[f64; 3]], d: f64, sides: usize) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let unit = |a: [f64; 3]| {
        let l = dot(a, a).sqrt().max(1e-15);
        [a[0] / l, a[1] / l, a[2] / l]
    };
    let n = path.len();
    let tangent = |i: usize| unit(sub(path[(i + 1).min(n - 1)], path[i.saturating_sub(1)]));
    // A frame carried along the wire so the facets do not twist.
    let t0 = tangent(0);
    let seed = if t0[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let mut x = unit(cross(cross(t0, seed), t0));
    let r = d / 2.0;
    let mut pts = Vec::new();
    for (i, c) in path.iter().enumerate() {
        let t = tangent(i);
        x = unit(sub(x, {
            let k = dot(x, t);
            [t[0] * k, t[1] * k, t[2] * k]
        }));
        let y = cross(t, x);
        for s in 0..sides {
            let a = std::f64::consts::TAU * s as f64 / sides as f64;
            let (sa, ca) = a.sin_cos();
            pts.push([
                c[0] + r * (ca * x[0] + sa * y[0]),
                c[1] + r * (ca * x[1] + sa * y[1]),
                c[2] + r * (ca * x[2] + sa * y[2]),
            ]);
        }
    }
    let (c0, c1) = (pts.len(), pts.len() + 1);
    pts.push(path[0]);
    pts.push(path[n - 1]);
    let at = |i: usize, s: usize| i * sides + s % sides;
    let mut tris = Vec::new();
    for s in 0..sides {
        for i in 0..n - 1 {
            tris.push([at(i, s), at(i, s + 1), at(i + 1, s + 1)]);
            tris.push([at(i, s), at(i + 1, s + 1), at(i + 1, s)]);
        }
        tris.push([c0, at(0, s + 1), at(0, s)]);
        tris.push([c1, at(n - 1, s), at(n - 1, s + 1)]);
    }
    (pts, tris)
}

/// Shared contexts of the file.
struct Ctx {
    geo: usize,
    prod: usize,
    pdef: usize,
    /// Part models written so far, by a hash of their STEP bytes: one
    /// product for each, shared by every board in the file.
    models: std::cell::RefCell<std::collections::HashMap<(usize, u64), Prod>>,
}

/// A product: (product definition, shape representation, origin axis).
type Prod = (usize, usize, usize);

/// A product with one solid: returns (product definition, shape
/// representation, its origin axis).
fn product(w: &mut W, cx: &Ctx, name: &str, solid: Option<usize>) -> (usize, usize, usize) {
    product_of(w, cx, name, solid.as_slice())
}

/// A product made of several solids.
fn product_of(w: &mut W, cx: &Ctx, name: &str, solids: &[usize]) -> (usize, usize, usize) {
    let n = text(name);
    let p = w.add(format!("PRODUCT('{n}','{n}','',(#{}))", cx.prod));
    w.add(format!("PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{p}))"));
    let pf = w.add(format!("PRODUCT_DEFINITION_FORMATION('','',#{p})"));
    let pd = w.add(format!(
        "PRODUCT_DEFINITION('design','',#{pf},#{})",
        cx.pdef
    ));
    let pds = w.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{pd})"));
    let origin = w.axis([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let items: String = solids.iter().map(|s| format!("#{s},")).collect();
    let rep = match solids {
        [_, ..] => w.add(format!(
            "ADVANCED_BREP_SHAPE_REPRESENTATION('{n}',({items}#{origin}),#{})",
            cx.geo
        )),
        [] => w.add(format!(
            "SHAPE_REPRESENTATION('{n}',(#{origin}),#{})",
            cx.geo
        )),
    };
    w.add(format!("SHAPE_DEFINITION_REPRESENTATION(#{pds},#{rep})"));
    (pd, rep, origin)
}

/// Puts a child product in the assembly where it stands (no transform).
fn place(
    w: &mut W,
    n: usize,
    parent: (usize, usize, usize),
    child: (usize, usize, usize),
    name: &str,
) {
    place_at(w, n, parent, child, name, parent.2);
}

/// Puts a child product in the assembly with its origin on axis `to` (an
/// AXIS2_PLACEMENT_3D in the parent's frame).
fn place_at(
    w: &mut W,
    n: usize,
    parent: (usize, usize, usize),
    child: (usize, usize, usize),
    name: &str,
    to: usize,
) {
    let t = text(name);
    let nauo = w.add(format!(
        "NEXT_ASSEMBLY_USAGE_OCCURRENCE('NAUO{n}','{t}','',#{},#{},$)",
        parent.0, child.0
    ));
    let pds = w.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{nauo})"));
    let idt = w.add(format!(
        "ITEM_DEFINED_TRANSFORMATION('','',#{},#{to})",
        child.2
    ));
    let rr = w.add(format!(
        "(REPRESENTATION_RELATIONSHIP('','',#{},#{})REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{idt})SHAPE_REPRESENTATION_RELATIONSHIP())",
        child.1, parent.1
    ));
    w.add(format!(
        "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{rr},#{pds})"
    ));
}

/// A colour on a solid.
fn style(w: &mut W, solid: usize, rgb: [u8; 3]) -> usize {
    let c = w.add(format!(
        "COLOUR_RGB('',{},{},{})",
        f(rgb[0] as f64 / 255.0),
        f(rgb[1] as f64 / 255.0),
        f(rgb[2] as f64 / 255.0)
    ));
    let fc = w.add(format!("FILL_AREA_STYLE_COLOUR('',#{c})"));
    let fa = w.add(format!("FILL_AREA_STYLE('',(#{fc}))"));
    let sf = w.add(format!("SURFACE_STYLE_FILL_AREA(#{fa})"));
    let ss = w.add(format!("SURFACE_SIDE_STYLE('',(#{sf}))"));
    let su = w.add(format!("SURFACE_STYLE_USAGE(.BOTH.,#{ss})"));
    let psa = w.add(format!("PRESENTATION_STYLE_ASSIGNMENT((#{su}))"));
    w.add(format!("STYLED_ITEM('color',(#{psa}),#{solid})"))
}

/// Writes each fitted part's own bodies: extrusions as prisms in place,
/// models (meshed) once each and placed per part. Adds the parts written
/// to `own` and returns the last assembly usage number.
#[allow(clippy::too_many_arguments)]
fn own_bodies(
    w: &mut W,
    cx: &Ctx,
    board: &Board,
    t: f64,
    models: &[Option<PartModel>],
    off: &std::collections::HashSet<usize>,
    top: (usize, usize, usize),
    mut k: usize,
    styled: &mut Vec<usize>,
    own: &mut std::collections::HashSet<usize>,
) -> usize {
    let g = &board.geometry;
    let (rows, whole) = (row_z(board, t), t);
    // Parts sharing one model file share one product.
    let mut same: std::collections::HashMap<&[u8], u32> = Default::default();
    let twin: Vec<u32> = g
        .models
        .iter()
        .enumerate()
        .map(|(i, m)| *same.entry(&m.step[..]).or_insert(i as u32))
        .collect();
    let key = |id: u32| {
        use std::hash::{Hash, Hasher};
        let b = g.models.get(id as usize).map_or(&[][..], |m| &m.step[..]);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        b.hash(&mut h);
        (b.len(), h.finish())
    };
    let mut count: std::collections::HashMap<usize, usize> = Default::default();
    for body in &g.bodies {
        let Some(ci) = body.component.map(|c| c as usize) else {
            continue;
        };
        let Some(comp) = board.components.get(ci) else {
            continue;
        };
        if off.contains(&ci) {
            continue;
        }
        let n = count.entry(ci).or_insert(0);
        *n += 1;
        let d = if *n == 1 {
            comp.designator.clone()
        } else {
            format!("{}_{}", comp.designator, n)
        };
        let (x0, y0) = (body.at.x.mm(), body.at.y.mm());
        let at = [body.at.x.mil(), body.at.y.mil()];
        let [low, t] = faces(board, &rows, whole, body.component, at);
        if let Some(e) = &body.extruded {
            let (s, c) = body.rotation_deg.to_radians().sin_cos();
            let mut v: Vec<[f64; 2]> = e
                .outline
                .iter()
                .map(|q| {
                    let (u, w) = (q[0] * 0.0254, q[1] * 0.0254);
                    [x0 + u * c - w * s, y0 + u * s + w * c]
                })
                .collect();
            v.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-4);
            if v.len() < 3 || area2(&v).abs() < 1e-8 {
                continue;
            }
            if area2(&v) < 0.0 {
                v.reverse();
            }
            let (lo, hi) = (e.lo.mm(), e.hi.mm());
            let (z0, z1) = if body.bottom {
                (low - hi, low - lo)
            } else {
                (t + lo, t + hi)
            };
            let solid = prism(w, &d, &[Ring::Poly(v)], z0, z1);
            styled.push(style(w, solid, e.color));
            let p = product(w, cx, &d, Some(solid));
            k += 1;
            place(w, k, top, p, &d);
            own.insert(ci);
            continue;
        }
        let id = twin.get(body.model as usize).copied().unwrap_or(body.model);
        let known = cx.models.borrow().get(&key(id)).copied();
        let p = match known {
            Some(p) => p,
            None => {
                let mname = g
                    .models
                    .get(id as usize)
                    .map(|m| m.name.clone())
                    .unwrap_or_default();
                let mname = if mname.is_empty() {
                    format!("Model{id}")
                } else {
                    mname
                };
                // The model's own faces where its file can be taken over,
                // else its triangles.
                let own = g.models.get(id as usize);
                let p = match own.and_then(|o| graft::graft(w, &o.step)) {
                    Some(p) => p,
                    None => {
                        let Some(Some(m)) = models.get(id as usize) else {
                            continue;
                        };
                        let solids = model_solids(w, &mname, m, styled);
                        if solids.is_empty() {
                            continue;
                        }
                        faceted_product(w, cx, &mname, &solids)
                    }
                };
                cx.models.borrow_mut().insert(key(id), p);
                p
            }
        };
        // The 3D view's placement: the model turned about x, y, z, then
        // about the board normal; on the bottom turned over about x.
        let [rx, ry, rz] = body.model_rotation_deg;
        let m = mul(
            rot((rz - body.rotation_deg).to_radians(), 2),
            mul(rot(ry.to_radians(), 1), rot(rx.to_radians(), 0)),
        );
        let flip = if body.bottom { -1.0 } else { 1.0 };
        let col = |j: usize| [m[0][j], flip * m[1][j], flip * m[2][j]];
        let dz = body.standoff.mm();
        let z = if body.bottom { low - dz } else { t + dz };
        let to = w.axis([x0, y0, z], col(2), col(0));
        k += 1;
        place_at(w, k, top, p, &d, to);
        own.insert(ci);
    }
    k
}

type Mat = [[f64; 3]; 3];

fn mul(a: Mat, b: Mat) -> Mat {
    let mut r = [[0.0; 3]; 3];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

fn rot(a: f64, axis: usize) -> Mat {
    let (s, c) = a.sin_cos();
    match axis {
        0 => [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]],
        1 => [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
        _ => [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
    }
}

/// A model mesh as faceted solids, one per face colour: vertices closer
/// than 0.1 um are welded and slivers dropped.
fn model_solids(w: &mut W, name: &str, m: &PartModel, styled: &mut Vec<usize>) -> Vec<usize> {
    let mut weld: std::collections::HashMap<[i64; 3], usize> = Default::default();
    let mut pts: Vec<[f64; 3]> = Vec::new();
    let ids: Vec<usize> = m
        .positions
        .iter()
        .map(|p| {
            let q = p.map(f64::from);
            let key = q.map(|v| (v * 1e4).round() as i64);
            *weld.entry(key).or_insert_with(|| {
                pts.push(q);
                pts.len() - 1
            })
        })
        .collect();
    let mut by_colour: std::collections::BTreeMap<[u8; 3], Vec<[usize; 3]>> = Default::default();
    for t in m.indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| i as usize);
        let (Some(&ia), Some(&ib), Some(&ic)) = (ids.get(a), ids.get(b), ids.get(c)) else {
            continue;
        };
        if ia == ib || ib == ic || ia == ic {
            continue;
        }
        let (p, q, r) = (pts[ia], pts[ib], pts[ic]);
        let u = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
        let v = [r[0] - p[0], r[1] - p[1], r[2] - p[2]];
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        if (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() < 1e-9 {
            continue;
        }
        let rgb = m.colors.get(a).copied().unwrap_or([168, 168, 172]);
        by_colour.entry(rgb).or_default().push([ia, ib, ic]);
    }
    let mut out = Vec::new();
    for (i, (rgb, tris)) in by_colour.into_iter().enumerate() {
        // Each solid gets its own points (the writer makes vertices).
        let mut map: std::collections::HashMap<usize, usize> = Default::default();
        let mut sp = Vec::new();
        let tris: Vec<[usize; 3]> = tris
            .iter()
            .map(|t| {
                t.map(|i| {
                    *map.entry(i).or_insert_with(|| {
                        sp.push(pts[i]);
                        sp.len() - 1
                    })
                })
            })
            .collect();
        let s = faceted(w, &format!("{name}_{}", i + 1), &sp, &tris);
        styled.push(style(w, s, rgb));
        out.push(s);
    }
    out
}

/// Each copper layer's [bottom, top] z (mm, board bottom at 0), top layer
/// first, from the stack-up scaled to the board's thickness `t`.
fn copper_z(board: &Board, t: f64) -> Vec<[f64; 2]> {
    let total = board.stackup.total_thickness().mm();
    let k = if total > 0.05 { t / total } else { 0.0 };
    let mut z = t;
    let mut out = Vec::new();
    for l in &board.stackup.layers {
        let d = l.thickness.mm() * k;
        if matches!(l.kind, trace_core::LayerKind::Copper) {
            out.push([z - d, z]);
        }
        z -= d;
    }
    out
}

/// The same for every copper and laminate layer (`flex::body_layers`).
fn row_z(board: &Board, t: f64) -> Vec<[f64; 2]> {
    let body = trace_core::flex::body_layers(board);
    let total: f64 = body.iter().map(|l| l.thickness.mm()).sum();
    let k = if total > 0.0 { t / total } else { 0.0 };
    let mut z = t;
    (body.iter())
        .map(|l| {
            let top = z;
            z -= l.thickness.mm() * k;
            [z, top]
        })
        .collect()
}

/// The board's bottom and top face under a part.
fn faces(board: &Board, rows: &[[f64; 2]], t: f64, comp: Option<u32>, at: [f64; 2]) -> [f64; 2] {
    if board.zones.is_empty() {
        return [0.0, t];
    }
    let (a, z) = trace_core::flex::span_under(board, comp, at);
    match (rows.get(z), rows.get(a)) {
        (Some(lo), Some(hi)) => [lo[0], hi[1]],
        _ => [0.0, t],
    }
}

/// A triangle mesh as a FACETED_BREP: shared points, a poly loop per
/// triangle on its plane (smaller than an advanced B-rep: no edges).
fn faceted(w: &mut W, name: &str, pts: &[[f64; 3]], tris: &[[usize; 3]]) -> usize {
    let ids: Vec<usize> = pts.iter().map(|&p| w.pt(p)).collect();
    let faces: Vec<String> = tris
        .iter()
        .map(|t| {
            let lp = w.add(format!(
                "POLY_LOOP('',(#{},#{},#{}))",
                ids[t[0]], ids[t[1]], ids[t[2]]
            ));
            let b = w.add(format!("FACE_OUTER_BOUND('',#{lp},.T.)"));
            let (a, p, q) = (pts[t[0]], pts[t[1]], pts[t[2]]);
            let u = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let v = [q[0] - a[0], q[1] - a[1], q[2] - a[2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let unit = |d: [f64; 3]| {
                let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-15);
                d.map(|x| x / l)
            };
            let pl = w.plane(a, unit(n), unit(u));
            format!("#{}", w.add(format!("FACE_SURFACE('',(#{b}),#{pl},.T.)")))
        })
        .collect();
    let shell = w.add(format!("CLOSED_SHELL('',({}))", faces.join(",")));
    w.add(format!("FACETED_BREP('{}',#{shell})", text(name)))
}

/// A product made of faceted solids.
fn faceted_product(w: &mut W, cx: &Ctx, name: &str, solids: &[usize]) -> (usize, usize, usize) {
    let n = text(name);
    let p = w.add(format!("PRODUCT('{n}','{n}','',(#{}))", cx.prod));
    w.add(format!("PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{p}))"));
    let pf = w.add(format!("PRODUCT_DEFINITION_FORMATION('','',#{p})"));
    let pd = w.add(format!(
        "PRODUCT_DEFINITION('design','',#{pf},#{})",
        cx.pdef
    ));
    let pds = w.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{pd})"));
    let origin = w.axis([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let items: String = solids.iter().map(|s| format!("#{s},")).collect();
    let rep = w.add(format!(
        "FACETED_BREP_SHAPE_REPRESENTATION('{n}',({items}#{origin}),#{})",
        cx.geo
    ));
    w.add(format!("SHAPE_DEFINITION_REPRESENTATION(#{pds},#{rep})"));
    (pd, rep, origin)
}

/// The board as an AP214 STEP file, parts as boxes or their extruded
/// bodies.
pub fn to_step(
    board: &Board,
    name: &str,
    opt: &StepOptions,
) -> Result<(String, StepReport), String> {
    to_step_with(board, name, opt, &[])
}

/// The board as an AP214 STEP file, with `models[i]` the mesh of
/// `board.geometry.models[i]` where it could be read.
pub fn to_step_with(
    board: &Board,
    name: &str,
    opt: &StepOptions,
    models: &[Option<PartModel>],
) -> Result<(String, StepReport), String> {
    let (mut w, cx) = begin();
    let mut styled = Vec::new();
    let (_, rep) = board_into(&mut w, &cx, board, name, opt, models, &mut styled)?;
    Ok((finish(w, &cx, &styled, name), rep))
}

/// One board in a STEP assembly: where its origin sits (mm), turned about
/// z (degrees), then turned over about x when `flipped`.
pub struct Placed<'a> {
    pub board: &'a Board,
    pub name: &'a str,
    pub at: [f64; 3],
    pub rotation_deg: f64,
    pub flipped: bool,
    pub models: &'a [Option<PartModel<'a>>],
}

/// Several boards as one AP214 assembly (a multi-board product): each
/// board a sub-assembly placed where it sits. A board that cannot be
/// written (no outline) is left out and its report says why.
pub fn to_step_assembly(
    name: &str,
    boards: &[Placed],
    opt: &StepOptions,
) -> Result<(String, Vec<Result<StepReport, String>>), String> {
    let (mut w, cx) = begin();
    let mut styled = Vec::new();
    let top = product(&mut w, &cx, name, None);
    let mut reports = Vec::new();
    let mut k = 0;
    for b in boards {
        match board_into(&mut w, &cx, b.board, b.name, opt, b.models, &mut styled) {
            Ok((p, r)) => {
                let flip = if b.flipped { -1.0 } else { 1.0 };
                let (s, c) = b.rotation_deg.to_radians().sin_cos();
                // Columns of Rz * diag(1, flip, flip).
                let x = [c, s, 0.0];
                let z = [0.0, 0.0, flip];
                let to = w.axis(b.at, z, x);
                k += 1;
                place_at(&mut w, 100_000 + k, top, p, b.name, to);
                reports.push(Ok(r));
            }
            Err(e) => reports.push(Err(e)),
        }
    }
    if k == 0 {
        return Err("no board could be written".into());
    }
    Ok((finish(w, &cx, &styled, name), reports))
}

/// A new file: its contexts and units.
fn begin() -> (W, Ctx) {
    let mut w = W {
        out: String::new(),
        n: 0,
    };
    let app = w.add("APPLICATION_CONTEXT('core data for automotive mechanical design processes')");
    w.add(format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"
    ));
    let prod = w.add(format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let pdef = w.add(format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
    ));
    let mm = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
    let rad = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
    let sr = w.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
    let unc = w.add(format!(
        "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#{mm},'distance_accuracy_value','confusion accuracy')"
    ));
    let geo = w.add(format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{unc}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},#{rad},#{sr}))REPRESENTATION_CONTEXT('Context #1','3D Context with UNIT and UNCERTAINTY'))"
    ));
    let cx = Ctx {
        geo,
        prod,
        pdef,
        models: Default::default(),
    };
    (w, cx)
}

/// The presentation list, then the file round the entities.
fn finish(mut w: W, cx: &Ctx, styled: &[usize], name: &str) -> String {
    let geo = cx.geo;
    let list: Vec<String> = styled.iter().map(|s| format!("#{s}")).collect();
    w.add(format!(
        "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({}),#{geo})",
        list.join(",")
    ));

    let mut s = String::new();
    s.push_str("ISO-10303-21;\nHEADER;\n");
    let _ = writeln!(
        s,
        "FILE_DESCRIPTION(('{} board and parts'),'2;1');",
        text(name)
    );
    let _ = writeln!(
        s,
        "FILE_NAME('{}.step','{}',(''),(''),'Trace {}','Trace','');",
        text(name),
        crate::assembly::today(),
        env!("CARGO_PKG_VERSION")
    );
    s.push_str("FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));\nENDSEC;\nDATA;\n");
    s.push_str(&w.out);
    s.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
    s
}

/// Writes one board (its solid, parts, plating, coins, enclosure, bond
/// wires) as an assembly product: returns that product and the report.
fn board_into(
    w: &mut W,
    cx: &Ctx,
    board: &Board,
    name: &str,
    opt: &StepOptions,
    models: &[Option<PartModel>],
    styled: &mut Vec<usize>,
) -> Result<((usize, usize, usize), StepReport), String> {
    let outline = ring_mm(&board.geometry.outline);
    if outline.len() < 3 || area2(&outline).abs() < 1e-6 {
        return Err("the board has no outline".into());
    }
    let mut rep = StepReport::default();
    let t = {
        let t = board.stackup.total_thickness().mm();
        if t > 0.05 {
            t
        } else {
            1.6
        }
    };
    rep.thickness = t;
    // Inner rings: cut-outs first, then holes, each kept only when clear
    // of the edge and of every ring before it.
    let mut rings = vec![Ring::Poly(outline.clone())];
    // (centre, radius) of each inner ring kept, for the overlap check.
    let mut kept: Vec<Kept> = Vec::new();
    let gap = 0.01;
    for s in &board.geometry.slots {
        let v = ring_mm(s);
        if v.len() < 3 || area2(&v).abs() < 1e-6 {
            continue;
        }
        let ok = v
            .iter()
            .all(|&p| inside(&outline, p) && edge_dist(&outline, p) > gap)
            && kept.iter().all(|(_, _, k)| {
                k.as_ref().is_some_and(|k| {
                    v.iter().all(|&p| !inside(k, p)) && k.iter().all(|&p| !inside(&v, p))
                })
            });
        if ok {
            let c = v.iter().fold([0.0, 0.0], |a, p| [a[0] + p[0], a[1] + p[1]]);
            let c = [c[0] / v.len() as f64, c[1] / v.len() as f64];
            let r = v
                .iter()
                .map(|p| (p[0] - c[0]).hypot(p[1] - c[1]))
                .fold(0.0, f64::max);
            kept.push((c, r, Some(v.clone())));
            rings.push(Ring::Poly(v));
            rep.cutouts += 1;
        }
    }
    let n_cut = kept.len();
    // Holes, largest first: (centre, diameter, slot length, slot angle).
    let mut holes: Vec<([f64; 2], f64, f64, f64)> = board
        .geometry
        .pads
        .iter()
        .filter(|p| p.hole.0 > 0)
        .map(|p| {
            (
                [p.at.x.mm(), p.at.y.mm()],
                p.hole.mm(),
                p.fab.slot.mm(),
                p.fab.slot_deg,
            )
        })
        .collect();
    if opt.vias {
        holes.extend(
            board
                .geometry
                .vias
                .iter()
                .filter(|v| v.hole.0 > 0)
                .map(|v| ([v.at.x.mm(), v.at.y.mm()], v.hole.mm(), 0.0, 0.0)),
        );
    }
    holes.retain(|h| h.1 >= opt.min_hole.max(0.01));
    holes.sort_by(|a, b| (b.1.max(b.2)).total_cmp(&a.1.max(a.2)));
    // A grid of kept holes, 2 mm cells, for the overlap check.
    let mut grid: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
    let cell = |p: [f64; 2]| ((p[0] / 2.0).floor() as i64, (p[1] / 2.0).floor() as i64);
    for (c, d, slot, deg) in holes {
        let reach = d.max(slot) / 2.0;
        let clear_edge = inside(&outline, c) && edge_dist(&outline, c) > reach + gap;
        let clear_cut = kept[..n_cut].iter().all(|(_, _, k)| {
            k.as_ref()
                .is_none_or(|k| !inside(k, c) && edge_dist(k, c) > reach + gap)
        });
        let (gx, gy) = cell(c);
        let span = (reach / 2.0).ceil() as i64 + 3;
        let mut clear_holes = true;
        'g: for ix in gx - span..=gx + span {
            for iy in gy - span..=gy + span {
                for &k in grid.get(&(ix, iy)).into_iter().flatten() {
                    let (kc, kr, _) = &kept[k];
                    if (kc[0] - c[0]).hypot(kc[1] - c[1]) < kr + reach + gap {
                        clear_holes = false;
                        break 'g;
                    }
                }
            }
        }
        if !(clear_edge && clear_cut && clear_holes) {
            rep.skipped += 1;
            continue;
        }
        grid.entry((gx, gy)).or_default().push(kept.len());
        kept.push((c, reach, None));
        if slot > d + 1e-6 {
            rings.push(Ring::Poly(slot_ring(c, d, slot, deg)));
        } else {
            rings.push(Ring::Circle(c, d / 2.0));
        }
        rep.holes += 1;
    }

    let top = product(w, cx, name, None);
    let steps = {
        let mil = |r: &Vec<Point>| -> Vec<[f64; 2]> {
            r.iter().map(|q| [q.x.mil(), q.y.mil()]).collect()
        };
        let g = &board.geometry;
        let cuts: Vec<_> = g.slots.iter().map(mil).collect();
        trace_core::flex::steps(board, &mil(&g.outline), &cuts)
    };
    let solids: Vec<usize> = if steps.is_empty() {
        vec![prism(w, "PCB", &rings, 0.0, t)]
    } else {
        // Zones without the outer layers: a solid for each thickness.
        let z = row_z(board, t);
        (steps.iter())
            .map(|s| {
                let mut own: Vec<Ring> = (s.rings.iter())
                    .map(|r| Ring::Poly(r.iter().map(|q| q.map(|v| v * 0.0254)).collect()))
                    .collect();
                let shape: Vec<Vec<[f64; 2]>> = (own.iter())
                    .filter_map(|r| match r {
                        Ring::Poly(p) => Some(p.clone()),
                        _ => None,
                    })
                    .collect();
                // The drilled holes that lie in it, clear of its edges.
                own.extend(rings[1 + n_cut..].iter().filter_map(|r| {
                    let (c, reach) = match r {
                        Ring::Circle(c, r) => (*c, *r),
                        Ring::Poly(p) => {
                            let n = p.len() as f64;
                            let c = [0, 1].map(|k| p.iter().map(|q| q[k]).sum::<f64>() / n);
                            let far = |q: &[f64; 2]| (q[0] - c[0]).hypot(q[1] - c[1]);
                            (c, p.iter().map(far).fold(0.0, f64::max))
                        }
                    };
                    let within = inside(&shape[0], c)
                        && shape[1..].iter().all(|h| !inside(h, c))
                        && shape.iter().all(|h| edge_dist(h, c) > reach + gap);
                    within.then(|| match r {
                        Ring::Circle(c, r) => Ring::Circle(*c, *r),
                        Ring::Poly(p) => Ring::Poly(p.clone()),
                    })
                }));
                prism(w, "PCB", &own, z[s.span.1][0], z[s.span.0][1])
            })
            .collect()
    };
    for s in &solids {
        styled.push(style(w, *s, [26, 92, 52]));
    }
    let bp = product_of(w, cx, &format!("{name}_PCB"), &solids);
    let mut k = 1;
    place(w, k, top, bp, "PCB");
    if opt.parts {
        let off = trace_core::variant::not_fitted(board);
        let mut own = std::collections::HashSet::new();
        if opt.models {
            k = own_bodies(w, cx, board, t, models, &off, top, k, styled, &mut own);
            rep.modelled = own.len();
            rep.parts += own.len();
        }
        let bodies: Vec<PartBody> = part_bodies(board);
        for b in bodies
            .iter()
            .filter(|b| !off.contains(&b.component) && !own.contains(&b.component))
        {
            let d = &board.components[b.component].designator;
            let c = &board.components[b.component];
            let at = [c.x.mil(), c.y.mil()];
            let [low, up] = faces(board, &row_z(board, t), t, Some(b.component as u32), at);
            let (z0, z1) = b.z(up);
            let sink = if b.bottom { low } else { 0.0 };
            let (z0, z1) = (z0 + sink, z1 + sink);
            let ring = Ring::Poly(b.corners.to_vec());
            let s = prism(w, d, &[ring], z0, z1);
            styled.push(style(w, s, b.colour));
            let p = product(w, cx, d, Some(s));
            k += 1;
            place(w, k, top, p, d);
            rep.parts += 1;
        }
    }
    for (i, e) in board.edge_plating.iter().enumerate() {
        let (a, b) = ([e.from.x.mm(), e.from.y.mm()], [e.to.x.mm(), e.to.y.mm()]);
        let Some(n) = outward(&outline, a, b) else {
            continue;
        };
        let off = |p: [f64; 2]| [p[0] + n[0] * EDGE_PLATING, p[1] + n[1] * EDGE_PLATING];
        // The wall over the edge, then its bare band on the top and bottom
        // faces (copper thickness, on the laminate).
        let band = e.band.mm().max(0.0);
        let inn = |p: [f64; 2]| [p[0] - n[0] * band, p[1] - n[1] * band];
        let mut solids = vec![(
            format!("EdgePlating{}", i + 1),
            Ring::Poly(vec![a, b, off(b), off(a)]),
            0.0,
            t,
        )];
        if band > 1e-3 {
            let face = vec![off(a), off(b), inn(b), inn(a)];
            for (side, z0, z1) in [("Top", t, t + CU), ("Bottom", -CU, 0.0)] {
                solids.push((
                    format!("EdgePlating{}_{side}", i + 1),
                    Ring::Poly(face.clone()),
                    z0,
                    z1,
                ));
            }
        }
        for (d, ring, z0, z1) in solids {
            let s = prism(w, &d, &[ring], z0, z1);
            styled.push(style(w, s, [214, 172, 82]));
            let p = product(w, cx, &d, Some(s));
            k += 1;
            place(w, k, top, p, &d);
        }
        rep.plated += 1;
    }
    // Copper coins: solid copper from the top of their upper copper layer
    // to the bottom of their lower one.
    let cu = copper_z(board, t);
    for (i, c) in board.coins.iter().enumerate() {
        let mut v = ring_mm(&c.outline);
        if v.len() < 3 || area2(&v).abs() < 1e-8 {
            continue;
        }
        if area2(&v) < 0.0 {
            v.reverse();
        }
        let (a, b) = (c.top.min(c.bottom) as usize, c.top.max(c.bottom) as usize);
        let (z0, z1) = match (cu.get(a), cu.get(b)) {
            (Some(hi), Some(lo)) => (lo[0], hi[1]),
            _ => (0.0, t),
        };
        if z1 - z0 < 1e-4 {
            continue;
        }
        let d = format!("Coin{}", i + 1);
        let s = prism(w, &d, &[Ring::Poly(v)], z0, z1);
        styled.push(style(w, s, [200, 120, 70]));
        let p = product(w, cx, &d, Some(s));
        k += 1;
        place(w, k, top, p, &d);
        rep.coins += 1;
    }
    // The enclosure: a box 1 mm thick, its walls `gap` clear of the
    // outline's bounds, floor under the bottom and lid over the top.
    if let Some(e) = board.enclosure {
        let (lo, hi) = outline
            .iter()
            .fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
                (
                    [lo[0].min(p[0]), lo[1].min(p[1])],
                    [hi[0].max(p[0]), hi[1].max(p[1])],
                )
            });
        let g = e.gap_mm.max(0.0);
        let th = 1.0;
        let (x0, y0, x1, y1) = (lo[0] - g, lo[1] - g, hi[0] + g, hi[1] + g);
        let (z0, z1) = (-e.floor_mm.max(0.0), t + e.lid_mm.max(0.0));
        let rect = |a: [f64; 2], b: [f64; 2]| Ring::Poly(vec![a, [b[0], a[1]], b, [a[0], b[1]]]);
        let parts = [
            (
                "Floor",
                rect([x0 - th, y0 - th], [x1 + th, y1 + th]),
                z0 - th,
                z0,
            ),
            (
                "Lid",
                rect([x0 - th, y0 - th], [x1 + th, y1 + th]),
                z1,
                z1 + th,
            ),
            ("WallS", rect([x0 - th, y0 - th], [x1 + th, y0]), z0, z1),
            ("WallN", rect([x0 - th, y1], [x1 + th, y1 + th]), z0, z1),
            ("WallW", rect([x0 - th, y0], [x0, y1]), z0, z1),
            ("WallE", rect([x1, y0], [x1 + th, y1]), z0, z1),
        ];
        let mut solids = Vec::new();
        for (n, ring, a, b) in parts {
            let s = prism(w, &format!("Enclosure{n}"), &[ring], a, b);
            styled.push(style(w, s, [176, 180, 186]));
            solids.push(s);
        }
        let p = product_of(w, cx, "Enclosure", &solids);
        k += 1;
        place(w, k, top, p, "Enclosure");
        rep.enclosure = true;
    }
    // Bond wires: a gold tube along the loop, up from the top copper.
    for (i, b) in board.bonds.iter().enumerate() {
        let d = b.diameter.mm();
        if d <= 0.0 {
            continue;
        }
        let path: Vec<[f64; 3]> = b
            .path(16)
            .into_iter()
            .map(|p| [p[0], p[1], t + CU + p[2]])
            .collect();
        let (pts, tris) = tube(&path, d, 8);
        let name = format!("BondWire{}", i + 1);
        let s = mesh(w, &name, &pts, &tris);
        let rgb = match b.metal {
            trace_core::BondMetal::Gold => [230, 190, 80],
            trace_core::BondMetal::Aluminium => [200, 200, 205],
            trace_core::BondMetal::Copper => [200, 120, 70],
        };
        styled.push(style(w, s, rgb));
        let p = product(w, cx, &name, Some(s));
        k += 1;
        place(w, k, top, p, &name);
        rep.bonds += 1;
    }
    Ok((top, rep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::*;

    #[test]
    fn boards_in_one_assembly() {
        let mut b = Board::default();
        b.geometry.outline = vec![
            Point::mil(0.0, 0.0),
            Point::mil(2000.0, 0.0),
            Point::mil(2000.0, 1000.0),
            Point::mil(0.0, 1000.0),
        ];
        let nob = Board::default();
        let placed = [
            Placed {
                board: &b,
                name: "Main",
                at: [0.0; 3],
                rotation_deg: 0.0,
                flipped: false,
                models: &[],
            },
            Placed {
                board: &b,
                name: "Top",
                at: [0.0, 25.4, 12.0],
                rotation_deg: 0.0,
                flipped: true,
                models: &[],
            },
            Placed {
                board: &nob,
                name: "Empty",
                at: [0.0; 3],
                rotation_deg: 0.0,
                flipped: false,
                models: &[],
            },
        ];
        let (s, r) = to_step_assembly("Sys", &placed, &StepOptions::default()).unwrap();
        assert!(r[0].is_ok() && r[1].is_ok() && r[2].is_err());
        assert!(
            s.contains("PRODUCT('Sys'")
                && s.contains("PRODUCT('Main'")
                && s.contains("PRODUCT('Top'")
        );
        assert_eq!(s.matches("MANIFOLD_SOLID_BREP").count(), 2);
        // The second board turned over about x at z = 12.
        assert!(s.contains("CARTESIAN_POINT('',(0.,25.4,12.))"));
        assert!(s.contains("DIRECTION('',(0.,0.,-1.))"));
    }

    #[test]
    fn writes_a_drilled_board_with_parts() {
        let mut b = Board::default();
        b.geometry.outline = vec![
            Point::mil(0.0, 0.0),
            Point::mil(2000.0, 0.0),
            Point::mil(2000.0, 1000.0),
            Point::mil(0.0, 1000.0),
        ];
        b.components.push(Component {
            designator: "J1".into(),
            footprint: "HDR".into(),
            library_ref: None,
            x: Length::from_mil(500.0),
            y: Length::from_mil(500.0),
            rotation_deg: 0.0,
            side: Side::Top,
            sheet: None,
            params: Default::default(),
            locked: false,
        });
        for (x, hole) in [(400.0, 40.0), (600.0, 40.0), (1990.0, 40.0), (605.0, 30.0)] {
            b.geometry.pads.push(Pad {
                layer: LayerRef::AllCopper,
                net: None,
                component: Some(0),
                name: "1".into(),
                at: Point::mil(x, 500.0),
                size_x: Length::from_mil(70.0),
                size_y: Length::from_mil(70.0),
                hole: Length::from_mil(hole),
                shape: PadShape::Round,
                rotation_deg: 0.0,
                outline: Vec::new(),
                stack: Vec::new(),
                fab: Default::default(),
            });
        }
        let (s, r) = to_step(&b, "test", &StepOptions::default()).unwrap();
        assert!(s.starts_with("ISO-10303-21;"));
        assert!(s.ends_with("END-ISO-10303-21;\n"));
        // Two holes kept; one crosses the edge, one overlaps another.
        assert_eq!(r.holes, 2);
        assert_eq!(r.skipped, 2);
        assert_eq!(r.parts, 1);
        assert_eq!(s.matches("CYLINDRICAL_SURFACE").count(), 2);
        assert_eq!(s.matches("MANIFOLD_SOLID_BREP").count(), 2);
        assert!(s.contains("PRODUCT('J1','J1'"));
        assert_eq!(r.plated, 0);
        assert!(s.contains("1.6"));
        // Each edge is used once each way.
        let edges = s.matches("EDGE_CURVE(").count();
        assert_eq!(s.matches("ORIENTED_EDGE(").count(), 2 * edges);
    }

    #[test]
    fn parts_with_their_own_models_and_extrusions() {
        let mut b = Board::default();
        b.geometry.outline = vec![
            Point::mil(0.0, 0.0),
            Point::mil(2000.0, 0.0),
            Point::mil(2000.0, 1000.0),
            Point::mil(0.0, 1000.0),
        ];
        for (i, d) in ["U1", "U2", "U3"].iter().enumerate() {
            b.components.push(Component {
                designator: (*d).into(),
                footprint: "X".into(),
                library_ref: None,
                x: Length::from_mil(400.0 + 500.0 * i as f64),
                y: Length::from_mil(500.0),
                rotation_deg: 0.0,
                side: if i == 1 { Side::Bottom } else { Side::Top },
                sheet: None,
                params: Default::default(),
                locked: false,
            });
        }
        b.geometry.models.push(Model3d {
            name: "tetra".into(),
            step: std::sync::Arc::new(Vec::new()),
        });
        let body = |c: u32, x: f64, bottom: bool, extruded: Option<Extrusion>| Body3d {
            component: Some(c),
            model: if extruded.is_some() { u32::MAX } else { 0 },
            at: Point::mil(x, 500.0),
            rotation_deg: 90.0,
            model_rotation_deg: [0.0; 3],
            standoff: Length::from_mil(0.0),
            bottom,
            opacity: 1.0,
            extruded,
        };
        b.geometry.bodies.push(body(0, 400.0, false, None));
        b.geometry.bodies.push(body(1, 900.0, true, None));
        b.geometry.bodies.push(body(
            2,
            1400.0,
            false,
            Some(Extrusion {
                outline: vec![[-50.0, -30.0], [50.0, -30.0], [50.0, 30.0], [-50.0, 30.0]],
                lo: Length::from_mil(0.0),
                hi: Length::from_mil(40.0),
                color: [10, 10, 10],
            }),
        ));
        let pos = [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        let idx = [0u32, 2, 1, 0, 1, 3, 1, 2, 3, 0, 3, 2];
        let col = [[200u8, 0, 0]; 4];
        let m = PartModel {
            positions: &pos,
            indices: &idx,
            colors: &col,
        };
        let (s, r) = to_step_with(&b, "test", &StepOptions::default(), &[Some(m)]).unwrap();
        assert_eq!(r.modelled, 3);
        assert_eq!(r.parts, 3);
        // The model is written once and placed twice; the extrusion is a
        // prism of its own.
        assert_eq!(s.matches("PRODUCT('tetra'").count(), 1);
        assert_eq!(s.matches("NEXT_ASSEMBLY_USAGE_OCCURRENCE(").count(), 4);
        assert!(s.contains("'U1'") && s.contains("'U2'") && s.contains("PRODUCT('U3'"));
        assert!(s.contains("COLOUR_RGB('',0.784314,0.,0.)"));
        // Board and extrusion; the tetrahedron is faceted.
        assert_eq!(s.matches("MANIFOLD_SOLID_BREP").count(), 2);
        assert_eq!(s.matches("FACETED_BREP('").count(), 1);
        assert_eq!(s.matches("POLY_LOOP(").count(), 4);
        // Without models the parts are left out (they have no pads).
        let o = StepOptions {
            models: false,
            ..Default::default()
        };
        let (_, r) = to_step_with(&b, "test", &o, &[Some(m)]).unwrap();
        assert_eq!(r.modelled, 0);
        // Two boards with the same model: it is written once in the file.
        let ms = [Some(m)];
        let one = |name| Placed {
            board: &b,
            name,
            at: [0.0; 3],
            rotation_deg: 0.0,
            flipped: false,
            models: &ms,
        };
        let (s, r) =
            to_step_assembly("Sys", &[one("A"), one("B")], &StepOptions::default()).unwrap();
        assert!(r.iter().all(|r| r.as_ref().is_ok_and(|r| r.modelled == 3)));
        assert_eq!(s.matches("PRODUCT('tetra'").count(), 1);
        assert_eq!(s.matches("FACETED_BREP('").count(), 1);
    }

    #[test]
    fn plated_edges_are_copper_outside_the_board() {
        let mut b = Board::default();
        b.geometry.outline = vec![
            Point::mil(0.0, 0.0),
            Point::mil(2000.0, 0.0),
            Point::mil(2000.0, 1000.0),
            Point::mil(0.0, 1000.0),
        ];
        // The right edge, given against the outline's direction, and a run
        // that is not on the outline (left out).
        for (a, c) in [
            ((2000.0, 1000.0), (2000.0, 0.0)),
            ((500.0, 500.0), (900.0, 500.0)),
        ] {
            b.edge_plating.push(EdgePlating {
                from: Point::mil(a.0, a.1),
                to: Point::mil(c.0, c.1),
                net: None,
                band: trace_core::EdgePlating::default_band(),
            });
        }
        let (s, r) = to_step(&b, "test", &StepOptions::default()).unwrap();
        assert_eq!(r.plated, 1);
        assert!(s.contains("PRODUCT('EdgePlating1','EdgePlating1'"));
        assert!(s.contains("PRODUCT('EdgePlating1_Top','EdgePlating1_Top'"));
        // The 1 mm band reaches in from the right edge to x = 49.8 mm.
        assert!(s.contains("49.8"), "no band on the face");
        // Outside the right edge (x = 50.8 mm), not inside the board.
        assert!(s.contains("50.825"), "plating not outside the edge");
        let o = ring_mm(&b.geometry.outline);
        let n = outward(&o, [50.8, 25.4], [50.8, 0.0]).unwrap();
        assert!((n[0] - 1.0).abs() < 1e-9 && n[1].abs() < 1e-9);
        let n = outward(&o, [0.0, 0.0], [50.8, 0.0]).unwrap();
        assert!(n[0].abs() < 1e-9 && (n[1] + 1.0).abs() < 1e-9);
    }

    #[test]
    fn coins_and_the_enclosure() {
        let mut b = Board::default();
        b.geometry.outline = vec![
            Point::mil(0.0, 0.0),
            Point::mil(2000.0, 0.0),
            Point::mil(2000.0, 1000.0),
            Point::mil(0.0, 1000.0),
        ];
        b.coins.push(Coin {
            outline: vec![
                Point::mil(100.0, 100.0),
                Point::mil(300.0, 100.0),
                Point::mil(300.0, 300.0),
                Point::mil(100.0, 300.0),
            ],
            top: 0,
            bottom: 1,
            net: None,
        });
        b.enclosure = Some(Enclosure {
            lid_mm: 5.0,
            floor_mm: 2.0,
            gap_mm: 1.0,
        });
        let (s, r) = to_step(&b, "test", &StepOptions::default()).unwrap();
        assert_eq!(r.coins, 1);
        assert!(r.enclosure);
        assert!(s.contains("PRODUCT('Coin1'"));
        assert!(s.contains("PRODUCT('Enclosure'"));
        // Board, coin, floor, lid and four walls.
        assert_eq!(s.matches("MANIFOLD_SOLID_BREP").count(), 8);
        // The lid's top 1.6 + 5 + 1 mm up, the floor 2 + 1 mm down.
        assert!(s.contains("7.6") && s.contains("-3.)"));
    }

    #[test]
    fn bond_wires_are_closed_gold_tubes() {
        let mut b = Board::default();
        b.geometry.outline = vec![
            Point::mil(0.0, 0.0),
            Point::mil(200.0, 0.0),
            Point::mil(200.0, 200.0),
            Point::mil(0.0, 200.0),
        ];
        b.bonds.push(WireBond::new(
            Point::mil(50.0, 50.0),
            Point::mil(120.0, 60.0),
            None,
        ));
        let (s, r) = to_step(&b, "test", &StepOptions::default()).unwrap();
        assert_eq!(r.bonds, 1);
        assert!(s.contains("PRODUCT('BondWire1','BondWire1'"));
        // Every edge of the tube is used by exactly two faces.
        let (pts, tris) = tube(&b.bonds[0].path(16), 0.025, 8);
        let mut used: std::collections::HashMap<(usize, usize), (u32, u32)> = Default::default();
        for t in &tris {
            for k in 0..3 {
                let (i, j) = (t[k], t[(k + 1) % 3]);
                let e = used.entry((i.min(j), i.max(j))).or_default();
                if i < j {
                    e.0 += 1;
                } else {
                    e.1 += 1;
                }
            }
        }
        assert!(used.values().all(|&c| c == (1, 1)), "not closed");
        assert_eq!(pts.len(), b.bonds[0].path(16).len() * 8 + 2);
        // Its top is the loop height over the board's top copper.
        let top = pts.iter().map(|p| p[2]).fold(f64::MIN, f64::max);
        assert!(top > 0.1, "{top}");
    }

    #[test]
    fn a_zone_without_upper_layers_is_a_lower_solid() {
        let a = trace_core::proxarray::ProxArray {
            cut: 8.0,
            ..Default::default()
        };
        let b = a.board().unwrap();
        let (s, rep) = to_step(&b, "array", &StepOptions::default()).unwrap();
        assert_eq!(s.matches("MANIFOLD_SOLID_BREP('PCB'").count(), 2);
        // The step's top: the lines on the lower board, over the ground.
        let z = 0.035 + 1.524 + 0.035;
        assert!((rep.thickness - 4.879).abs() < 0.01);
        assert!(
            s.contains(&format!(",{z})")) || s.contains(&format!(",{z:.3})")),
            "no {z}"
        );
    }

    #[test]
    fn a_connector_keeps_its_round_faces() {
        let sma = trace_core::connmodel::EdgeSma::default().step("SMA");
        let m = trace_step::mesh(&sma).unwrap();
        // As big as the maker's drawing says: barrel, flange, pin, legs.
        let (lo, hi) = m.bounds().unwrap();
        let want = [[-4.76, -11.35, -4.38], [4.76, 4.75, 5.14]];
        for k in 0..3 {
            assert!((lo[k] as f64 - want[0][k]).abs() < 0.01, "{lo:?}");
            assert!((hi[k] as f64 - want[1][k]).abs() < 0.01, "{hi:?}");
        }
        // Whole all round: each quarter of the barrel has metal at its
        // outside, and the mesh holds the volume it should.
        for (sx, sz) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            let n = (m.positions.iter())
                .filter(|p| p[1] < -2.0 && sx * p[0] > 1.0 && sz * (p[2] - 0.38) > 1.0)
                .count();
            assert!(n > 50, "{sx} {sz}: {n}");
        }
        let v: f64 = (m.indices.chunks_exact(3))
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|k| m.positions[t[k] as usize].map(f64::from));
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.0
            })
            .sum();
        assert!((v - 431.2).abs() < 9.0, "{v}");
        // On the board it is taken over whole, without its mesh.
        let a = trace_core::proxarray::ProxArray {
            cut: 8.0,
            ..Default::default()
        };
        let (s, rep) = to_step(&a.board().unwrap(), "array", &StepOptions::default()).unwrap();
        assert_eq!((rep.parts, rep.modelled), (1, 1));
        let n = |t: &str, k: &str| t.matches(k).count();
        let own = String::from_utf8(sma).unwrap();
        for k in ["CYLINDRICAL_SURFACE", "CONICAL_SURFACE"] {
            assert!(n(&own, k) > 10 && n(&s, k) >= n(&own, k), "{k}");
        }
        assert_eq!(n(&s, "FACETED_BREP"), 0);
        // Read back, it stands on the lines, out past the edge.
        let (lo, hi) = trace_step::mesh(s.as_bytes()).unwrap().bounds().unwrap();
        let y0 = a.board().unwrap();
        let edge = (y0.geometry.outline.iter().map(|q| q.y.mm())).fold(f64::MAX, f64::min);
        assert!(
            (lo[1] as f64 - (edge - 11.35)).abs() < 0.02,
            "{lo:?} {edge}"
        );
        let z = 2.0 * 0.035 + 1.524;
        assert!((lo[2] as f64 - (z - 4.38)).abs() < 0.02, "{lo:?}");
        assert!((hi[2] as f64 - (z + 5.14)).abs() < 0.02, "{hi:?}");
    }
}
