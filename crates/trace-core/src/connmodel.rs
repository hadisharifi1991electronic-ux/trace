//! 3D models of connectors, made as STEP files with true round faces: the
//! same model then shows in Trace's 3D view, goes into the board's STEP
//! file and is embedded in an Altium board. Dimensions are mm.
//!
//! A model is a few solids, each with its colour: plates (an outline with
//! round holes, raised) and turned parts (a profile round an axis). Round
//! faces are written in halves, as most CAD programs write them.

use std::fmt::Write;

const GOLD: [u8; 3] = [212, 175, 85];
const PTFE: [u8; 3] = [240, 240, 234];

/// A right-handed frame: origin, then the axes u, v and w.
#[derive(Clone, Copy)]
pub struct Frame {
    pub o: [f64; 3],
    pub u: [f64; 3],
    pub v: [f64; 3],
    pub w: [f64; 3],
}

impl Frame {
    /// w along y: u is z and v is x.
    pub fn along_y(o: [f64; 3]) -> Frame {
        Frame {
            o,
            u: [0.0, 0.0, 1.0],
            v: [1.0, 0.0, 0.0],
            w: [0.0, 1.0, 0.0],
        }
    }

    fn at(&self, p: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|k| self.o[k] + p[0] * self.u[k] + p[1] * self.v[k] + p[2] * self.w[k])
    }
}

/// A STEP file (AP214, mm) of one part made of coloured solids.
#[derive(Default)]
pub struct Step {
    out: String,
    n: usize,
    solids: Vec<usize>,
    styled: Vec<usize>,
}

fn num(v: f64) -> String {
    let v = if v.abs() < 5e-10 { 0.0 } else { v };
    let s = format!("{v:.6}");
    s.trim_end_matches('0').to_string()
}

fn ids(v: &[usize]) -> String {
    let v: Vec<String> = v.iter().map(|i| format!("#{i}")).collect();
    v.join(",")
}

/// An edge and whether it is walked from its start to its end.
type Walk = Vec<(usize, bool)>;

fn back(v: &Walk) -> Walk {
    v.iter().rev().map(|&(e, s)| (e, !s)).collect()
}

fn area(p: &[[f64; 2]]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1])
        .sum::<f64>()
        / 2.0
}

impl Step {
    fn add(&mut self, e: impl AsRef<str>) -> usize {
        self.n += 1;
        let _ = writeln!(self.out, "#{}={};", self.n, e.as_ref());
        self.n
    }

    fn triple(&mut self, kind: &str, p: [f64; 3]) -> usize {
        let [x, y, z] = p.map(num);
        self.add(format!("{kind}('',({x},{y},{z}))"))
    }

    fn vertex(&mut self, p: [f64; 3]) -> usize {
        let c = self.triple("CARTESIAN_POINT", p);
        self.add(format!("VERTEX_POINT('',#{c})"))
    }

    fn axis(&mut self, o: [f64; 3], z: [f64; 3], x: [f64; 3]) -> usize {
        let p = self.triple("CARTESIAN_POINT", o);
        let (a, b) = (self.triple("DIRECTION", z), self.triple("DIRECTION", x));
        self.add(format!("AXIS2_PLACEMENT_3D('',#{p},#{a},#{b})"))
    }

    fn line(&mut self, a: (usize, [f64; 3]), b: (usize, [f64; 3])) -> usize {
        let d = [0, 1, 2].map(|k| b.1[k] - a.1[k]);
        let l = d.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
        let p = self.triple("CARTESIAN_POINT", a.1);
        let d = self.triple("DIRECTION", d.map(|v| v / l));
        let v = self.add(format!("VECTOR('',#{d},1.)"));
        let c = self.add(format!("LINE('',#{p},#{v})"));
        self.add(format!("EDGE_CURVE('',#{},#{},#{c},.T.)", a.0, b.0))
    }

    fn plane(&mut self, o: [f64; 3], n: [f64; 3], x: [f64; 3]) -> usize {
        let a = self.axis(o, n, x);
        self.add(format!("PLANE('',#{a})"))
    }

    /// A face; its loops run anticlockwise round its outward normal, holes
    /// the other way. `sense`: the surface's own normal points outward.
    fn face(&mut self, surface: usize, sense: bool, loops: &[Walk]) -> usize {
        let mut bounds = Vec::new();
        for (i, l) in loops.iter().enumerate() {
            let tf = |b| if b { ".T." } else { ".F." };
            let e: Vec<usize> = (l.iter())
                .map(|&(e, s)| self.add(format!("ORIENTED_EDGE('',*,*,#{e},{})", tf(s))))
                .collect();
            let lp = self.add(format!("EDGE_LOOP('',({}))", ids(&e)));
            let kind = ["FACE_OUTER_BOUND", "FACE_BOUND"][i.min(1)];
            bounds.push(self.add(format!("{kind}('',#{lp},.T.)")));
        }
        self.add(format!(
            "ADVANCED_FACE('',({}),#{surface},{})",
            ids(&bounds),
            if sense { ".T." } else { ".F." }
        ))
    }

    /// A circle about `f`'s w axis through (`r`, at w = `s`) in two halves:
    /// its vertices on +u and -u, and the arcs from one to the other.
    fn circle(&mut self, f: &Frame, c: [f64; 2], r: f64, s: f64) -> Round {
        let a = f.at([c[0] + r, c[1], s]);
        let b = f.at([c[0] - r, c[1], s]);
        let (va, vb) = (self.vertex(a), self.vertex(b));
        let ax = self.axis(f.at([c[0], c[1], s]), f.w, f.u);
        let cc = self.add(format!("CIRCLE('',#{ax},{})", num(r)));
        Round {
            v: [(va, a), (vb, b)],
            arc: [
                self.add(format!("EDGE_CURVE('',#{va},#{vb},#{cc},.T.)")),
                self.add(format!("EDGE_CURVE('',#{vb},#{va},#{cc},.T.)")),
            ],
        }
    }

    /// The round face between two circles on one axis, `lo` below `hi`
    /// along it, in two halves; `outer`: the solid lies inside it.
    #[allow(clippy::too_many_arguments)]
    fn band(
        &mut self,
        f: &Frame,
        c: [f64; 2],
        (lo, rl, sl): (&Round, f64, f64),
        (hi, rh, sh): (&Round, f64, f64),
        outer: bool,
        faces: &mut Vec<usize>,
    ) {
        let surface = if (rl - rh).abs() < 1e-9 {
            let a = self.axis(f.at([c[0], c[1], sl]), f.w, f.u);
            self.add(format!("CYLINDRICAL_SURFACE('',#{a},{})", num(rl)))
        } else {
            // From the narrow end, widening along its axis.
            let up = rh > rl;
            let (r, s) = if up { (rl, sl) } else { (rh, sh) };
            let w = if up { f.w } else { f.w.map(|v| -v) };
            let a = self.axis(f.at([c[0], c[1], s]), w, f.u);
            let half = ((rh - rl).abs() / (sh - sl)).atan();
            self.add(format!("CONICAL_SURFACE('',#{a},{},{half:.9})", num(r)))
        };
        let l = [self.line(lo.v[0], hi.v[0]), self.line(lo.v[1], hi.v[1])];
        for i in 0..2 {
            let e: Walk = vec![
                (lo.arc[i], true),
                (l[1 - i], true),
                (hi.arc[i], false),
                (l[i], false),
            ];
            let e = if outer { e } else { back(&e) };
            faces.push(self.face(surface, outer, &[e]));
        }
    }

    fn solid(&mut self, faces: &[usize], name: &str, color: [u8; 3]) {
        let sh = self.add(format!("CLOSED_SHELL('',({}))", ids(faces)));
        let s = self.add(format!("MANIFOLD_SOLID_BREP('{name}',#{sh})"));
        let [r, g, b] = color.map(|v| num(v as f64 / 255.0));
        let c = self.add(format!("COLOUR_RGB('',{r},{g},{b})"));
        let c = self.add(format!("FILL_AREA_STYLE_COLOUR('',#{c})"));
        let c = self.add(format!("FILL_AREA_STYLE('',(#{c}))"));
        let c = self.add(format!("SURFACE_STYLE_FILL_AREA(#{c})"));
        let c = self.add(format!("SURFACE_SIDE_STYLE('',(#{c}))"));
        let c = self.add(format!("SURFACE_STYLE_USAGE(.BOTH.,#{c})"));
        let c = self.add(format!("PRESENTATION_STYLE_ASSIGNMENT((#{c}))"));
        let c = self.add(format!("STYLED_ITEM('color',(#{c}),#{s})"));
        self.solids.push(s);
        self.styled.push(c);
    }

    /// An outline in u and v raised from w = `lo` to `hi`, with round holes
    /// (centre, radius).
    pub fn plate(
        &mut self,
        f: &Frame,
        name: &str,
        color: [u8; 3],
        outline: &[[f64; 2]],
        holes: &[([f64; 2], f64)],
        [lo, hi]: [f64; 2],
    ) {
        let mut p = outline.to_vec();
        if area(&p) < 0.0 {
            p.reverse();
        }
        let n = p.len();
        let mut faces = Vec::new();
        let [b, t] = [lo, hi].map(|z| -> Vec<(usize, [f64; 3])> {
            (p.iter())
                .map(|q| f.at([q[0], q[1], z]))
                .map(|q| (self.vertex(q), q))
                .collect()
        });
        let eb: Vec<usize> = (0..n).map(|i| self.line(b[i], b[(i + 1) % n])).collect();
        let et: Vec<usize> = (0..n).map(|i| self.line(t[i], t[(i + 1) % n])).collect();
        let up: Vec<usize> = (0..n).map(|i| self.line(b[i], t[i])).collect();
        for i in 0..n {
            let j = (i + 1) % n;
            let d = [p[j][0] - p[i][0], p[j][1] - p[i][1]];
            let l = d[0].hypot(d[1]).max(1e-12);
            let dir = |a: f64, b: f64| [0, 1, 2].map(|k| (a * f.u[k] + b * f.v[k]) / l);
            let s = self.plane(b[i].1, dir(d[1], -d[0]), dir(d[0], d[1]));
            let e = vec![(eb[i], true), (up[j], true), (et[i], false), (up[i], false)];
            faces.push(self.face(s, true, &[e]));
        }
        let mut top: Vec<Walk> = vec![et.iter().map(|&e| (e, true)).collect()];
        let mut bottom: Vec<Walk> = vec![eb.iter().rev().map(|&e| (e, false)).collect()];
        for &(c, r) in holes {
            let (a, z) = (self.circle(f, c, r, lo), self.circle(f, c, r, hi));
            self.band(f, c, (&a, r, lo), (&z, r, hi), false, &mut faces);
            top.push(back(&z.walk()));
            bottom.push(a.walk());
        }
        let s = self.plane(f.at([0.0, 0.0, hi]), f.w, f.u);
        faces.push(self.face(s, true, &top));
        let s = self.plane(f.at([0.0, 0.0, lo]), f.w.map(|v| -v), f.u);
        faces.push(self.face(s, true, &bottom));
        self.solid(&faces, name, color);
    }

    /// A closed profile of (radius, w) turned round the frame's w axis. An
    /// end on the axis must be square to it (no pointed tips).
    pub fn turned(&mut self, f: &Frame, name: &str, color: [u8; 3], profile: &[[f64; 2]]) {
        let mut p = profile.to_vec();
        if area(&p) < 0.0 {
            p.reverse();
        }
        let n = p.len();
        let c = [0.0; 2];
        let rounds: Vec<Option<Round>> = (p.iter())
            .map(|q| (q[0] > 1e-9).then(|| self.circle(f, c, q[0], q[1])))
            .collect();
        let mut faces = Vec::new();
        for i in 0..n {
            let j = (i + 1) % n;
            let (a, b) = (p[i], p[j]);
            if (a[1] - b[1]).abs() < 1e-9 {
                // A flat ring or disc, looking up w where the profile runs
                // towards the axis.
                let up = b[0] < a[0];
                let (big, small) = if up { (i, j) } else { (j, i) };
                let Some(o) = &rounds[big] else { continue };
                let mut loops = vec![o.walk()];
                loops.extend(rounds[small].as_ref().map(|r| back(&r.walk())));
                if !up {
                    loops = loops.iter().map(back).collect();
                }
                let w = if up { f.w } else { f.w.map(|v| -v) };
                let s = self.plane(f.at([0.0, 0.0, a[1]]), w, f.u);
                faces.push(self.face(s, true, &loops));
            } else if let (Some(ra), Some(rb)) = (&rounds[i], &rounds[j]) {
                let (x, y) = ((ra, a[0], a[1]), (rb, b[0], b[1]));
                let outer = b[1] > a[1];
                let (lo, hi) = if outer { (x, y) } else { (y, x) };
                self.band(f, c, lo, hi, outer, &mut faces);
            }
        }
        self.solid(&faces, name, color);
    }

    /// The file, as one part called `name`.
    pub fn finish(mut self, name: &str) -> Vec<u8> {
        let app =
            self.add("APPLICATION_CONTEXT('core data for automotive mechanical design processes')");
        self.add(format!(
            "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"
        ));
        let pc = self.add(format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
        let dc = self.add(format!(
            "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
        ));
        let mm = self.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let rad = self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
        let sr = self.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
        let unc = self.add(format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-05),#{mm},'distance_accuracy_value','confusion accuracy')"
        ));
        let geo = self.add(format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{unc}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},#{rad},#{sr}))REPRESENTATION_CONTEXT('Context #1','3D Context with UNIT and UNCERTAINTY'))"
        ));
        let p = self.add(format!("PRODUCT('{name}','{name}','',(#{pc}))"));
        self.add(format!("PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{p}))"));
        let pf = self.add(format!("PRODUCT_DEFINITION_FORMATION('','',#{p})"));
        let pd = self.add(format!("PRODUCT_DEFINITION('design','',#{pf},#{dc})"));
        let ps = self.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{pd})"));
        let o = self.axis([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let list = ids(&self.solids);
        let rep = self.add(format!(
            "ADVANCED_BREP_SHAPE_REPRESENTATION('{name}',(#{o},{list}),#{geo})"
        ));
        self.add(format!("SHAPE_DEFINITION_REPRESENTATION(#{ps},#{rep})"));
        let list = ids(&self.styled);
        self.add(format!(
            "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({list}),#{geo})"
        ));
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('{name}'),'2;1');\n\
             FILE_NAME('{name}.step','2026-01-01T00:00:00',(''),(''),'Trace','Trace','');\n\
             FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\nENDSEC;\nDATA;\n\
             {}ENDSEC;\nEND-ISO-10303-21;\n",
            self.out
        )
        .into_bytes()
    }
}

/// A circle in two halves.
struct Round {
    v: [(usize, [f64; 3]); 2],
    arc: [usize; 2],
}

impl Round {
    /// Round it, anticlockwise about the axis.
    fn walk(&self) -> Walk {
        self.arc.iter().map(|&e| (e, true)).collect()
    }
}

/// An SMA jack for a board's edge. The board's edge is at y = 0 with the
/// board on +y, x runs along the edge, and z = 0 is the copper its pin
/// lies on: the frame a part on that edge is placed by.
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeSma {
    /// The flange's square side and its thickness.
    pub flange: f64,
    pub flange_t: f64,
    /// The threaded barrel, from the flange to its end.
    pub barrel: f64,
    /// The pin's radius on the board and its length there.
    pub pin_r: f64,
    pub pin_on: f64,
    /// The centre contact's radius inside.
    pub core_r: f64,
    /// Legs: middle to middle, width, thickness and length on the board.
    pub leg_span: f64,
    pub leg_w: f64,
    pub leg_t: f64,
    pub leg_l: f64,
    /// Depth of the lower legs' upper face under z = 0 (0: no lower legs).
    pub grip: f64,
}

impl Default for EdgeSma {
    /// Amphenol's 132289, for a 1.57 mm board.
    fn default() -> Self {
        EdgeSma {
            flange: 9.52,
            flange_t: 1.65,
            barrel: 9.7,
            pin_r: 0.38,
            pin_on: 4.6,
            core_r: 0.635,
            leg_span: 8.5,
            leg_w: 1.02,
            leg_t: 1.02,
            leg_l: 4.75,
            grip: 1.73,
        }
    }
}

impl EdgeSma {
    /// The model as a STEP file. The mating end follows the SMA jack's
    /// interface: 1/4-36 thread (as rings), PTFE flush with the metal, and
    /// a 1.27 mm contact with a 0.94 mm bore.
    pub fn step(&self, name: &str) -> Vec<u8> {
        let mut s = Step::default();
        // The pin lies on the copper.
        let f = Frame::along_y([0.0, 0.0, self.pin_r]);
        let (h, c) = (self.flange / 2.0, 0.4_f64.min(self.flange / 8.0));
        let (t, end) = (-self.flange_t, -self.flange_t - self.barrel);
        // PTFE inside the metal, a 50 ohm size for the contact.
        let bore = (self.core_r * 3.27).clamp(self.core_r + 0.3, 2.3);
        let square = [
            [h, h - c],
            [h - c, h],
            [c - h, h],
            [-h, h - c],
            [-h, c - h],
            [c - h, -h],
            [h - c, -h],
            [h, c - h],
        ];
        s.plate(&f, "Flange", GOLD, &square, &[([0.0; 2], bore)], [t, 0.0]);
        // The barrel: a relief at the flange, thread, a chamfered end.
        let (major, minor, pitch) = (3.15, 2.75, 0.7056);
        let mut p = vec![[bore, t], [minor, t]];
        let turns = ((self.barrel - 1.7) / pitch).floor().max(0.0) as usize;
        let from = end + 0.5 + turns as f64 * pitch;
        for i in 0..turns {
            let y = from - i as f64 * pitch;
            p.push([minor, y]);
            p.push([major, y - 0.44 * pitch]);
            p.push([major, y - 0.56 * pitch]);
        }
        p.extend([[minor, end + 0.5], [minor, end], [bore, end]]);
        s.turned(&f, "Barrel", GOLD, &p);
        let k = self.core_r;
        let ptfe = [[k, 0.0], [k, end], [bore, end], [bore, 0.0]];
        s.turned(&f, "Insulator", PTFE, &ptfe);
        // Pin and contact in one piece.
        let (r, l, tip) = (self.pin_r, self.pin_on, 0.25 * self.pin_r);
        let hole = (0.74 * k).min(0.47);
        let deep = 2.5_f64.min(self.barrel / 2.0);
        let mut p = vec![[0.0, l], [r - tip, l], [r, l - tip]];
        if (k - r).abs() > 1e-6 {
            p.extend([[r, 0.0], [k, 0.0]]);
        }
        p.extend([[k, end], [hole, end], [hole, end + deep], [0.0, end + deep]]);
        s.turned(&f, "Contact", GOLD, &p);
        // Legs, as outlines in z and x.
        let g = Frame::along_y([0.0; 3]);
        for x in [-self.leg_span / 2.0, self.leg_span / 2.0] {
            let (a, b) = (x - self.leg_w / 2.0, x + self.leg_w / 2.0);
            let mut leg = |lo: f64, hi: f64| {
                let ring = [[lo, a], [hi, a], [hi, b], [lo, b]];
                s.plate(&g, "Leg", GOLD, &ring, &[], [0.0, self.leg_l]);
            };
            leg(0.0, self.leg_t);
            if self.grip > 0.0 {
                leg(-self.grip - self.leg_t, -self.grip);
            }
        }
        s.finish(name)
    }
}

/// Puts a model on part `component`, its origin at `at`.
pub fn mount(b: &mut crate::Board, component: u32, at: crate::Point, name: &str, step: Vec<u8>) {
    b.geometry.bodies.push(crate::Body3d {
        component: Some(component),
        model: b.geometry.models.len() as u32,
        at,
        rotation_deg: 0.0,
        model_rotation_deg: [0.0; 3],
        standoff: crate::Length(0),
        bottom: false,
        opacity: 1.0,
        extruded: None,
    });
    b.geometry.models.push(crate::Model3d {
        name: format!("{name}.step"),
        step: std::sync::Arc::new(step),
    });
}
