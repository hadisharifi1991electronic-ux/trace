//! Where the return current of the lit net flows (R): under the track in
//! its plane, and round the gaps and layer changes that send it elsewhere.
//! The planes are read in the background, once for each state of the board.

use crate::canvas::View;
use crate::modes::{BAD, GOOD, QUIET, WARN};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Shape, Stroke};
use std::sync::{mpsc, Arc};
use trace_core::returns::{Break, Map, Return, Why};
use trace_core::Board;

const UNDER: Color32 = Color32::from_rgb(72, 208, 255);
const ROUND: Color32 = Color32::from_rgb(255, 158, 44);
const LOST: Color32 = Color32::from_rgb(255, 84, 84);
/// A way round shorter than this (mil) is told, but is no trouble.
const FAR: f64 = 200.0;

type Key = (u64, u32);
type Made = (Key, Arc<Map>, Option<Return>);

#[derive(Default)]
pub struct ReturnView {
    pub on: bool,
    /// The planes of one state of the board.
    map: Option<(u64, Arc<Map>)>,
    got: Option<(Key, Option<Return>)>,
    job: Option<(Key, mpsc::Receiver<Made>)>,
    next: usize,
}

impl ReturnView {
    /// The planes, if they are known for this state of the board.
    pub fn planes(&self, stamp: u64) -> Option<Arc<Map>> {
        self.map
            .as_ref()
            .filter(|m| m.0 == stamp)
            .map(|m| m.1.clone())
    }

    /// The return current of `net`, once it is known.
    pub fn keep(&mut self, ctx: &egui::Context, board: &Board, stamp: u64, net: u32) {
        let key = (stamp, net);
        if let Some((_, rx)) = &self.job {
            match rx.try_recv() {
                Ok((k, map, r)) => {
                    self.map = Some((k.0, map));
                    self.got = Some((k, r));
                    self.next = 0;
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Given up on: not again for the same board and net.
                    self.got = self.job.take().map(|j| (j.0, None));
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if self.got.as_ref().is_some_and(|g| g.0 == key) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (board, ctx) = (crate::sinceview::bare(board), ctx.clone());
        let map = (self.map.take()).filter(|m| m.0 == stamp).map(|m| m.1);
        std::thread::spawn(move || {
            let map = map.unwrap_or_else(|| Arc::new(Map::new(&board)));
            let r = map.of(&board, net);
            let _ = tx.send((key, map, r));
            ctx.request_repaint();
        });
        self.job = Some((key, rx));
    }

    fn of(&self, key: Key) -> Option<&Option<Return>> {
        self.got.as_ref().filter(|g| g.0 == key).map(|g| &g.1)
    }

    /// What it says on the net's card.
    pub fn lines(&self, stamp: u64, net: u32, mm: bool) -> Vec<(String, Color32)> {
        if !self.on {
            return vec![("R shows where its return current flows".into(), QUIET)];
        }
        let Some(r) = self.of((stamp, net)) else {
            return vec![("Return current: looking…".into(), QUIET)];
        };
        let Some(r) = r else {
            return vec![("Return current: no plane carries it".into(), QUIET)];
        };
        let lost = r.breaks.iter().filter(|b| b.way.is_none()).count();
        let round = (r.breaks.iter()).filter(|b| b.way.is_some());
        let longest = round.clone().map(|b| b.long).fold(0.0, f64::max);
        let n = round.count();
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let mut out = Vec::new();
        if r.under.is_empty() {
            out.push(("Return current: no plane under it".into(), BAD));
        } else if n + lost == 0 {
            out.push(("Return current stays under it all along".into(), GOOD));
        }
        if n > 0 {
            let c = if longest > FAR { WARN } else { QUIET };
            let l = length(longest, mm);
            let text = format!("Return current goes round {n} place{}, up to {l}", s(n));
            out.push((text, c));
        }
        if lost > 0 {
            let text = format!("No way for its return current at {lost} place{}", s(lost));
            out.push((text, BAD));
        }
        if n + lost > 0 {
            out.push(("G goes to the next such place".into(), QUIET));
        }
        out
    }

    /// The next place where it leaves the track, and what happens there.
    pub fn go(&mut self, mm: bool) -> Option<([f64; 4], String)> {
        let r = self.got.as_ref()?.1.as_ref()?;
        let n = r.breaks.len();
        let i = self.next % n.max(1);
        let b = r.breaks.get(i)?;
        self.next = i + 1;
        let c = (room(b), says(b, mm));
        Some((c.0, format!("{} ({} of {n})", c.1, i + 1)))
    }

    /// The current over the board: dashes that run along its way.
    pub fn draw(&self, ui: &egui::Ui, view: &View, key: Key, mm: bool) -> Vec<Shape> {
        let mut out = Vec::new();
        let Some(Some(r)) = self.of(key) else {
            return out;
        };
        let at = |p: &[f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
        let t = ui.input(|i| i.time);
        let run = |out: &mut Vec<Shape>, pts: &[Pos2], c: Color32| {
            out.push(Shape::line(
                pts.to_vec(),
                Stroke::new(6.0_f32, Color32::from_black_alpha(190)),
            ));
            out.push(Shape::line(
                pts.to_vec(),
                Stroke::new(2.5_f32, c.gamma_multiply(0.35)),
            ));
            dashes(
                out,
                pts,
                (t * 26.0) as f32,
                Stroke::new(3.0_f32, c),
                view.rect,
            );
        };
        for (_, pts) in &r.under {
            run(&mut out, &pts.iter().map(at).collect::<Vec<_>>(), UNDER);
        }
        let font = FontId::proportional(12.5);
        for b in &r.breaks {
            let (from, to) = (at(&b.from), at(&b.to));
            let label = match &b.way {
                Some(way) => {
                    for (_, pts) in way {
                        run(&mut out, &pts.iter().map(at).collect::<Vec<_>>(), ROUND);
                    }
                    // Where it goes from one plane to another.
                    for w in way.windows(2) {
                        let ends = [w[0].1.last(), w[1].1.first()].map(|p| p.map_or(from, at));
                        out.push(Shape::line_segment(ends, Stroke::new(2.5_f32, ROUND)));
                        for p in ends {
                            out.push(Shape::circle_filled(p, 5.0, Color32::BLACK));
                            out.push(Shape::circle_filled(p, 3.5, ROUND));
                        }
                    }
                    let mid = way.iter().map(|l| &l.1).max_by_key(|l| l.len());
                    let mid = mid.map_or(from, |l| at(&l[l.len() / 2]));
                    let caps = match b.caps.is_empty() {
                        true => String::new(),
                        false => format!(" by {}", b.caps.join(", ")),
                    };
                    (mid, format!("{}{caps}", length(b.long, mm)), ROUND)
                }
                None => {
                    out.push(Shape::line_segment([from, to], Stroke::new(3.0_f32, LOST)));
                    let c = from + (to - from) * 0.5;
                    for d in [egui::vec2(6.0, 6.0), egui::vec2(6.0, -6.0)] {
                        for (w, k) in [(6.0_f32, Color32::BLACK), (3.0, LOST)] {
                            out.push(Shape::line_segment([c - d, c + d], Stroke::new(w, k)));
                        }
                    }
                    (c, "no way".to_string(), LOST)
                }
            };
            // Names only where there is room for them.
            if view.scale > 0.12 && view.rect.contains(label.0) {
                let (p, text, c) = label;
                let g = ui.painter().layout_no_wrap(text, font.clone(), c);
                let r = Align2::LEFT_BOTTOM.anchor_size(p + egui::vec2(9.0, -7.0), g.size());
                let back = Color32::from_rgba_unmultiplied(16, 18, 22, 225);
                out.push(Shape::rect_filled(
                    r.expand2(egui::vec2(5.0, 2.0)),
                    4.0,
                    back,
                ));
                out.push(Shape::galley(r.min, g, c));
            }
        }
        let soon = std::time::Duration::from_millis(33);
        ui.ctx().request_repaint_after(soon);
        out
    }
}

/// What would bring the current back: the new vias, or the spot for a
/// capacitor, and its way then.
pub fn draw_fix(out: &mut Vec<Shape>, view: &View, f: &trace_core::returnfix::Fix) {
    let at = |p: &[f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
    for (_, pts) in &f.way {
        let pts: Vec<Pos2> = pts.iter().map(at).collect();
        for s in [
            Stroke::new(6.0_f32, Color32::from_black_alpha(190)),
            Stroke::new(3.0_f32, GOOD),
        ] {
            out.push(Shape::line(pts.clone(), s));
        }
    }
    let ring = |out: &mut Vec<Shape>, p: &[f64; 2], r: f32| {
        let (p, r) = (at(p), (r * view.scale).max(6.0));
        for s in [
            Stroke::new(6.0_f32, Color32::BLACK),
            Stroke::new(3.0_f32, GOOD),
        ] {
            out.push(Shape::circle_stroke(p, r, s));
        }
    };
    for p in &f.vias {
        ring(out, p, 12.0);
    }
    if let Some((p, _)) = &f.cap {
        ring(out, p, 38.0);
    }
}

/// Where a break is, with its way round.
pub fn room(b: &Break) -> [f64; 4] {
    let ends = [b.from, b.to];
    let way = b.way.iter().flatten().flat_map(|l| &l.1);
    let c = (ends.iter().chain(way)).fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |c, p| {
        [
            c[0].min(p[0]),
            c[1].min(p[1]),
            c[2].max(p[0]),
            c[3].max(p[1]),
        ]
    });
    let m = 60.0;
    [c[0] - m, c[1] - m, c[2] + m, c[3] + m]
}

/// What happens there, as a sentence.
pub fn says(b: &Break, mm: bool) -> String {
    let words = b.words(&|v| length(v, mm));
    let mut words = words.chars();
    let first = words.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + words.as_str()
}

/// The same in a few words, how far it goes round first.
pub fn brief(b: &Break, net: &str, mm: bool) -> String {
    let far = match &b.way {
        None => "no way".to_string(),
        Some(_) => length(b.long, mm),
    };
    let why = match b.why {
        Why::Gap => "gap",
        Why::Change => "layer change",
    };
    let nets = match b.nets[0] == b.nets[1] {
        true => String::new(),
        false => format!(", {} to {}", b.nets[0], b.nets[1]),
    };
    let caps = match b.caps.is_empty() {
        true => String::new(),
        false => format!(", by {}", b.caps.join(", ")),
    };
    format!("{far}   {net}   {why}{nets}{caps}")
}

pub fn length(v: f64, mm: bool) -> String {
    if mm {
        format!("{:.1} mm", v * 0.0254)
    } else {
        format!("{v:.0} mil")
    }
}

/// Dashes of 9 with gaps of 7 along `pts`, moved on by `shift`; only those
/// in sight.
fn dashes(out: &mut Vec<Shape>, pts: &[Pos2], shift: f32, s: Stroke, seen: egui::Rect) {
    const DASH: f32 = 9.0;
    const EVERY: f32 = 16.0;
    // Where the first dash begins, on the way along.
    let mut from = shift.rem_euclid(EVERY) - EVERY;
    let seen = seen.expand(20.0);
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let l = (b - a).length();
        if l < 1e-3 {
            continue;
        }
        let u = (b - a) / l;
        if seen.intersects(egui::Rect::from_two_pos(a, b)) {
            let mut x = from;
            while x < l {
                let (p, q) = (a + u * x.max(0.0), a + u * (x + DASH).min(l));
                if x + DASH > 0.0 && seen.contains(p) {
                    out.push(Shape::line_segment([p, q], s));
                }
                x += EVERY;
            }
        }
        from = (from - l).rem_euclid(EVERY) - EVERY;
    }
}
