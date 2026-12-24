//! The Cut tool: the board's cross-section under the pointer, square across
//! the track it is on, or along a line drawn over the board.

use crate::scene::{Scene, Slot};
use eframe::egui::{self, pos2, vec2, Color32, FontId, Pos2, Rect, RichText, Shape, Stroke};
use trace_core::section::{across, section, Section, What};
use trace_core::{LayerKind, Stackup};

type P = [f64; 2];

const LINE: Color32 = Color32::from_rgb(255, 255, 255);
const HEIGHT: f32 = 190.0;

#[derive(Default)]
pub struct CutView {
    /// The line cut along, and whether a click or a drag has fixed it.
    line: Option<[P; 2]>,
    pub pinned: bool,
    /// Where a drag began.
    from: Option<P>,
    kept: Option<(u64, [P; 2], Section)>,
    /// How far along the line the pointer is in the drawing.
    along: Option<f64>,
}

impl CutView {
    pub fn clear(&mut self) {
        *self = CutView::default();
    }

    /// The pointer over the board: the cut follows it until it is pinned.
    pub fn follow(&mut self, scene: &Scene, p: P, active: Slot, tol: f64, span: f64) {
        if self.pinned || self.from.is_some() {
            return;
        }
        let layer = match active {
            Slot::Copper(l) => Some(l),
            _ => None,
        };
        let flat = [[p[0] - span / 2.0, p[1]], [p[0] + span / 2.0, p[1]]];
        self.line = Some(across(&scene.board, p, layer, tol, span).unwrap_or(flat));
    }

    /// A click fixes the cut where it is, and lets go of a fixed one.
    pub fn click(&mut self) {
        self.pinned = !self.pinned && self.line.is_some();
    }

    /// A drag draws the line; `square` keeps it to steps of 45 degrees.
    pub fn drag(&mut self, start: P, now: P, square: bool) {
        self.from = Some(start);
        let mut d = [now[0] - start[0], now[1] - start[1]];
        if square {
            let n = d[0].hypot(d[1]);
            let a = (d[1].atan2(d[0]) / std::f64::consts::FRAC_PI_4).round();
            let a = a * std::f64::consts::FRAC_PI_4;
            d = [n * a.cos(), n * a.sin()];
        }
        self.line = Some([start, [start[0] + d[0], start[1] + d[1]]]);
    }

    pub fn drop(&mut self) {
        if self.from.take().is_some() {
            self.pinned = true;
        }
    }

    /// The line over the board.
    pub fn draw(&self, shapes: &mut Vec<Shape>, view: &crate::canvas::View) {
        let Some([a, b]) = self.line else { return };
        let at = |p: P| view.to_screen(p[0] as f32, p[1] as f32);
        let (p, q) = (at(a), at(b));
        let d = (q - p).normalized();
        let side = vec2(-d.y, d.x) * 6.0;
        for (w, c) in [(4.0_f32, Color32::from_black_alpha(170)), (1.6, LINE)] {
            for s in [[p, q], [p - side, p + side], [q - side, q + side]] {
                shapes.push(Shape::line_segment(s, Stroke::new(w, c)));
            }
        }
        if let Some(k) = self.along {
            let n = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-9);
            let t = (k / n) as f32;
            let c = p + (q - p) * t;
            shapes.push(Shape::circle_filled(c, 5.0, crate::MEASURE));
            shapes.push(Shape::circle_stroke(
                c,
                5.0,
                Stroke::new(1.5_f32, Color32::BLACK),
            ));
        }
    }

    /// The cross-section, in a strip along the bottom of the board view.
    /// Gives the net clicked there.
    pub fn strip(
        &mut self,
        ui: &egui::Ui,
        area: Rect,
        scene: &Scene,
        stack: &Stackup,
        mm: bool,
    ) -> Option<u32> {
        let line = self.line?;
        if (self.kept.as_ref()).is_none_or(|k| (k.0, k.1) != (scene.stamp, line)) {
            let s = section(&scene.board, line[0], line[1]);
            self.kept = Some((scene.stamp, line, s));
        }
        let cut = &self.kept.as_ref()?.2;
        let mut picked = None;
        let mut along = None;
        let width = area.width() - 24.0;
        egui::Area::new(egui::Id::new("cut_strip"))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(area.left() + 12.0, area.bottom() - HEIGHT - 58.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgb(24, 27, 32))
                    .stroke(Stroke::new(1.0_f32, crate::studio::ACCENT))
                    .rounding(7.0)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(width - 16.0);
                        (picked, along) = drawing(ui, cut, scene, stack, mm, self.pinned);
                    });
            });
        self.along = along;
        picked
    }
}

fn length(v: f64, mm: bool) -> String {
    if mm {
        format!("{:.3} mm", v * 0.0254)
    } else if v < 100.0 {
        format!("{v:.1} mil")
    } else {
        format!("{v:.0} mil")
    }
}

/// What a piece of copper is, how wide, how far from the next and from the
/// copper over and under it.
fn describe(cut: &Section, i: usize, scene: &Scene, stack: &Stackup, mm: bool) -> String {
    let p = &cut.pieces[i];
    let net = |n: Option<u32>| {
        n.and_then(|n| scene.board.nets.get(n as usize))
            .map_or("no net", |n| n.name.as_str())
    };
    let name =
        |l: u8| (cut.slabs.iter().find(|s| s.copper == Some(l))).map_or("", |s| s.name.as_str());
    let what = match p.what {
        What::Track => "track",
        What::Pad => "pad",
        What::Via => "via",
        What::Area => "copper area",
    };
    let mut out = format!(
        "{}: {what} on {}, {} wide",
        net(p.net),
        name(p.layer),
        length(p.to - p.from, mm)
    );
    let ends = [p.from > 1e-6, p.to < cut.length - 1e-6];
    if p.what == What::Area && ends != [true, true] {
        out = format!("{}: {what} on {}", net(p.net), name(p.layer));
    }
    match cut.gaps(i) {
        [Some(a), Some(b)] if (a - b).abs() < 0.05 => {
            out += &format!("   ·   gap {} each side", length(a, mm));
        }
        [a, b] => {
            for (g, side) in [(a, "left"), (b, "right")] {
                if let Some(g) = g {
                    out += &format!("   ·   gap {} {side}", length(g, mm));
                }
            }
        }
    }
    for (near, word) in cut.planes(i).into_iter().zip(["under", "over"]) {
        if let Some((l, h)) = near {
            out += &format!("   ·   {} {word} {}", length(h, mm), name(l));
        }
    }
    if let Some(z) = ohms(cut, i, scene, stack) {
        out += &format!("   ·   {z}");
    }
    out
}

/// A track's impedance over the planes it has here; of the pair, where the
/// other half runs beside it.
fn ohms(cut: &Section, i: usize, scene: &Scene, stack: &Stackup) -> Option<String> {
    let p = &cut.pieces[i];
    if p.what != What::Track || cut.planes(i) == [None, None] {
        return None;
    }
    let geo = trace_core::impedance::layer_geometry(stack);
    let l = geo.iter().find(|l| l.copper == p.layer)?;
    let net = |n: Option<u32>| Some(scene.board.nets.get(n? as usize)?.name.as_str());
    let partner = net(p.net).and_then(|n| scene.pair_of.get(n)).map(|x| &x.1);
    let beside = (cut.pieces.iter())
        .filter(|q| q.layer == p.layer && q.what == What::Track)
        .filter(|q| partner.is_some_and(|n| net(q.net) == Some(n.as_str())))
        .map(|q| (q.from - p.to).max(p.from - q.to))
        .filter(|s| *s > 0.0)
        .min_by(f64::total_cmp);
    let w = p.to - p.from;
    let (z, what) = match beside {
        Some(s) => (l.zdiff(w, s), "ohm as a pair"),
        None => (l.z0(w), "ohm"),
    };
    (z.is_finite() && z > 1.0).then(|| format!("about {z:.0} {what}"))
}

fn drawing(
    ui: &mut egui::Ui,
    cut: &Section,
    scene: &Scene,
    stack: &Stackup,
    mm: bool,
    pinned: bool,
) -> (Option<u32>, Option<f64>) {
    let depth = cut.slabs.last().map_or(0.0, |s| s.bottom);
    let quiet = Color32::from_gray(150);
    if depth <= 0.0 || cut.length <= 0.0 {
        ui.label("This board has no layer thicknesses: set them in the Layer Stack Manager.");
        return (None, None);
    }
    let head = ui.allocate_space(vec2(ui.available_width(), 18.0)).1;
    let foot_h = 16.0;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), egui::Sense::click());
    let names = 96.0;
    let field = Rect::from_min_max(rect.min + vec2(names, 0.0), rect.max - vec2(8.0, foot_h));
    let xs = field.width() as f64 / cut.length;
    let x = |v: f64| field.left() + (v * xs) as f32;
    // Heights are not to scale: a thick core would leave a track and the
    // plane under it a few pixels. Every layer gets room to be read, the
    // thicker the more; the figures say how thick each is.
    let room = |s: &trace_core::section::Slab| match s.kind {
        LayerKind::Copper => 2.2,
        LayerKind::SolderMask => 1.0,
        _ => 1.5 + (s.bottom - s.top).max(0.0).sqrt(),
    };
    let unit = field.height() as f64 / cut.slabs.iter().map(room).sum::<f64>();
    let mut edges = vec![(0.0, 0.0)];
    for s in &cut.slabs {
        let y = edges[edges.len() - 1].1 + room(s) * unit;
        edges.push((s.bottom, y));
    }
    let z = |v: f64| {
        let i = (edges.partition_point(|e| e.0 < v)).clamp(1, edges.len() - 1);
        let ((a, p), (b, q)) = (edges[i - 1], edges[i]);
        let t = if b > a { (v - a) / (b - a) } else { 0.0 };
        field.top() + (p + (q - p) * t.clamp(0.0, 1.0)) as f32
    };
    let paint = ui.painter_at(rect);
    let bar = |a: f64, b: f64, t: f64, u: f64| {
        // Thin copper still shows.
        let (t, u) = (z(t), z(u).max(z(t) + 2.0));
        Rect::from_min_max(pos2(x(a), t), pos2(x(b).max(x(a) + 1.0), u))
    };
    // The materials, only where there is board. Between tracks on an inner
    // layer is the laminate, on an outer one air.
    let last = cut.slabs.iter().filter_map(|s| s.copper).max().unwrap_or(0);
    let mut shade = false;
    for s in &cut.slabs {
        let fill = match (&s.kind, s.copper) {
            (LayerKind::SolderMask, _) => Color32::from_rgb(32, 92, 58),
            (_, Some(l)) if l == 0 || l == last => continue,
            (_, Some(_)) => Color32::from_rgb(88, 82, 60),
            _ => {
                shade = !shade;
                match shade {
                    true => Color32::from_rgb(94, 88, 64),
                    false => Color32::from_rgb(80, 75, 56),
                }
            }
        };
        for [a, b] in &cut.board {
            paint.rect_filled(bar(*a, *b, s.top, s.bottom), 0.0, fill);
        }
    }
    let font = FontId::proportional(11.0);
    // Holes: the drill through everything, its plating, then the copper.
    for b in &cut.barrels {
        let to = |l: u8| cut.copper(l).unwrap_or([0.0, depth]);
        let (top, end) = (to(b.layers[0])[0], to(b.layers[1])[1]);
        if b.plated {
            let wall = 1.0_f64.max(1.5 / xs);
            let wide = bar(b.from - wall, b.to + wall, top, end);
            paint.rect_filled(wide, 0.0, Color32::from_rgb(196, 140, 72));
        }
        paint.rect_filled(
            bar(b.from, b.to, top, end),
            0.0,
            Color32::from_rgb(12, 13, 16),
        );
    }
    let hover = resp.hover_pos().filter(|p| field.contains(*p));
    // The piece under the pointer, else the one the cut was made for.
    let mut on = None;
    let mut near = None::<(f64, usize)>;
    for (i, p) in cut.pieces.iter().enumerate() {
        let Some([t, u]) = cut.copper(p.layer) else {
            continue;
        };
        let r = bar(p.from, p.to, t, u);
        let c = scene.color_of(Slot::Copper(p.layer));
        let hole = |b: &&trace_core::section::Barrel| b.from < p.to && b.to > p.from;
        // Copper stops at the holes in it.
        let mut left = vec![[p.from, p.to]];
        for b in cut.barrels.iter().filter(hole) {
            let through = p.layer >= b.layers[0] && p.layer <= b.layers[1];
            if through {
                left = (left.into_iter())
                    .flat_map(|[a, z]| [[a, z.min(b.from)], [a.max(b.to), z]])
                    .filter(|[a, z]| z > a)
                    .collect();
            }
        }
        for [a, b] in left {
            paint.rect_filled(bar(a, b, t, u), 0.0, Color32::from_rgb(c[0], c[1], c[2]));
        }
        if hover.is_some_and(|h| r.expand2(vec2(2.0, 4.0)).contains(h)) {
            on = Some(i);
        }
        if p.what == What::Track {
            let off = ((p.from + p.to) / 2.0 - cut.length / 2.0).abs();
            let size = p.to - p.from;
            if off < size.max(cut.length * 0.02) && near.is_none_or(|n| off < n.0) {
                near = Some((off, i));
            }
        }
    }
    let shown = on.or(near.map(|n| n.1).filter(|_| hover.is_none()));
    if let Some(i) = shown {
        let p = &cut.pieces[i];
        if let Some([t, u]) = cut.copper(p.layer) {
            let r = bar(p.from, p.to, t, u).expand(1.5);
            paint.rect_stroke(r, 0.0, Stroke::new(1.5_f32, LINE));
            // Down and up to the planes next to it.
            let mid = x((p.from + p.to) / 2.0);
            for (l, _) in cut.planes(i).into_iter().flatten() {
                if let Some([a, b]) = cut.copper(l) {
                    let (from, to) = if l > p.layer {
                        (z(u), z(a))
                    } else {
                        (z(b), z(t))
                    };
                    let s = Stroke::new(1.5_f32, crate::MEASURE);
                    paint.line_segment([pos2(mid, from), pos2(mid, to)], s);
                }
            }
        }
    }
    // Layer names, those that would overprint left out.
    let mut free = f32::MIN;
    for s in cut.slabs.iter().filter(|s| s.copper.is_some()) {
        let y = z((s.top + s.bottom) / 2.0).clamp(field.top() + 6.0, field.bottom() - 6.0);
        if y < free {
            continue;
        }
        free = y + 12.0;
        let c = s
            .copper
            .map_or([200; 3], |l| scene.color_of(Slot::Copper(l)));
        let c = Color32::from_rgb(c[0], c[1], c[2]);
        let at = pos2(rect.left(), y);
        paint.text(at, egui::Align2::LEFT_CENTER, &s.name, font.clone(), c);
    }
    // Each dielectric's thickness, where it has the room.
    for s in &cut.slabs {
        if s.kind == LayerKind::Dielectric && z(s.bottom) - z(s.top) > 12.0 {
            let er = s.er.map_or(String::new(), |e| format!("  Er {e:.2}"));
            let at = pos2(field.right() - 6.0, z((s.top + s.bottom) / 2.0));
            let text = format!("{}{er}", length(s.bottom - s.top, mm));
            let ink = Color32::from_rgb(225, 220, 200);
            paint.text(at, egui::Align2::RIGHT_CENTER, text, font.clone(), ink);
        }
    }
    // Under it: the length.
    let y = rect.bottom() - 7.0;
    let (l, r) = (pos2(field.left(), y), pos2(field.right(), y));
    paint.line_segment([l, r], Stroke::new(1.0_f32, quiet));
    let text = format!(
        " {} across, widths to scale, heights not ",
        length(cut.length, mm)
    );
    let g = ui.fonts(|f| f.layout_no_wrap(text, font, quiet));
    let at: Pos2 = pos2(field.center().x, y) - g.size() / 2.0;
    let back = Rect::from_min_size(at, g.size());
    paint.rect_filled(back, 0.0, Color32::from_rgb(24, 27, 32));
    paint.galley(at, g, quiet);

    let text = match shown {
        Some(i) => RichText::new(describe(cut, i, scene, stack, mm)).color(LINE),
        None if pinned => RichText::new("Point at copper to read it, click it to light its net")
            .color(quiet),
        None => RichText::new(
            "Point at a track to cut across it. Click keeps the cut, a drag cuts along a line (Shift: 45°)",
        )
        .color(quiet),
    };
    ui.put(head, egui::Label::new(text.size(13.0)).truncate());
    let net = resp
        .clicked()
        .then(|| on.and_then(|i| cut.pieces[i].net))
        .flatten();
    let along = hover.map(|h| (h.x - field.left()) as f64 / xs);
    (net, along)
}
