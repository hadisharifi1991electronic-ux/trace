//! Airlines on the canvas: what is still to be connected, worked out in the
//! background after each edit.

use crate::canvas::View;
use eframe::egui::{self, Color32, Shape, Stroke};
use std::sync::mpsc::{Receiver, TryRecvError};
use trace_core::airlines::{airlines, Airline};
use trace_core::Board;

pub const STORE_KEY: &str = "airlines";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Which {
    #[default]
    All,
    /// The highlighted net, and the net being routed.
    Net,
    None,
}

impl Which {
    pub const ALL: [Which; 3] = [Which::All, Which::Net, Which::None];

    pub fn label(self) -> &'static str {
        match self {
            Which::All => "Every net",
            Which::Net => "Highlighted net",
            Which::None => "Hidden",
        }
    }

    pub fn from_store(s: Option<String>) -> Which {
        let find = |s: String| Self::ALL.into_iter().find(|w| w.label() == s);
        s.and_then(find).unwrap_or_default()
    }
}

#[derive(Default)]
pub struct Airlines {
    pub which: Which,
    list: Vec<Airline>,
    /// The generation of the board that `list` belongs to.
    of: Option<u64>,
    running: Option<(u64, Receiver<Vec<Airline>>)>,
}

/// The nets being routed, where the route has come to, and from where.
#[derive(Clone, Copy)]
pub struct Routing<'a> {
    pub nets: &'a [Option<u32>],
    pub tip: [f64; 2],
    pub from: [f64; 2],
}

/// What of the drawing the lines depend on.
pub struct Now<'a> {
    pub selected: Option<u32>,
    pub routing: Option<Routing<'a>>,
    /// A part being moved: it draws its own.
    pub moving: Option<u32>,
}

impl Airlines {
    pub fn new(store: Option<String>) -> Airlines {
        Airlines {
            which: Which::from_store(store),
            ..Default::default()
        }
    }

    pub fn reset(&mut self) {
        self.list.clear();
        self.of = None;
        self.running = None;
    }

    pub fn tick(&mut self, board: &mut Board, generation: u64, ctx: &egui::Context) {
        if let Some((g, rx)) = &self.running {
            match rx.try_recv() {
                Ok(list) => {
                    self.list = list;
                    self.of = Some(*g);
                    self.running = None;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.of = Some(*g);
                    self.running = None;
                }
            }
        }
        if self.which == Which::None || self.of == Some(generation) {
            return;
        }
        // A copy without the 3D models, which are not needed.
        let models = std::mem::take(&mut board.geometry.models);
        let copy = board.clone();
        board.geometry.models = models;
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(airlines(&copy));
            ctx.request_repaint();
        });
        self.running = Some((generation, rx));
    }

    /// The far end of the connection that a route of `net` begun at `from`
    /// is making.
    pub fn goal(&self, net: u32, from: [f64; 2]) -> Option<[f64; 2]> {
        let far = |a: [f64; 2]| (a[0] - from[0]).hypot(a[1] - from[1]);
        (self.list.iter().filter(|l| l.net == net))
            .min_by(|a, b| {
                let near = |l: &Airline| far(l.ends[0]).min(far(l.ends[1]));
                near(a).total_cmp(&near(b))
            })
            .map(|l| l.ends[usize::from(far(l.ends[0]) <= far(l.ends[1]))])
    }

    pub fn draw(&self, shapes: &mut Vec<Shape>, view: &View, area: egui::Rect, now: &Now) {
        if self.which == Which::None {
            return;
        }
        let at = |p: [f64; 2]| view.to_screen(p[0] as f32, p[1] as f32);
        let mut line = |a, b, width: f32, alpha: u8| {
            let (a, b) = (at(a), at(b));
            if egui::Rect::from_two_pos(a, b).intersects(area) {
                let c = Color32::from_rgba_unmultiplied(205, 215, 230, alpha);
                shapes.push(Shape::line_segment([a, b], Stroke::new(width, c)));
            }
        };
        // So many lines that they would hide the board are drawn fainter.
        let faint = (300.0 / self.list.len().max(1) as f64).sqrt().min(1.0);
        let far = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        for l in &self.list {
            if now.moving.is_some() && l.parts.contains(&now.moving) {
                continue;
            }
            if now.routing.is_some_and(|r| r.nets.contains(&Some(l.net))) {
                continue;
            }
            let lit = now.selected == Some(l.net);
            if self.which == Which::Net && !lit {
                continue;
            }
            let quiet = now.routing.is_some() || (now.selected.is_some() && !lit);
            let (w, alpha) = match (lit, quiet) {
                (true, _) => (1.6, 255),
                (_, true) => (1.0, (45.0 * faint).max(14.0) as u8),
                _ => (1.0, (130.0 * faint).max(30.0) as u8),
            };
            line(l.ends[0], l.ends[1], w, alpha);
        }
        // The net being routed: the line it is routing runs from the end of
        // the route, the others stay.
        let Some(Routing { nets, tip, from }) = now.routing else {
            return;
        };
        for net in nets.iter().flatten() {
            let mine: Vec<&Airline> = self.list.iter().filter(|l| l.net == *net).collect();
            // The line that leaves nearest to where the route began.
            let near = |l: &Airline| far(l.ends[0], from).min(far(l.ends[1], from));
            let first = mine
                .iter()
                .copied()
                .min_by(|a, b| near(a).total_cmp(&near(b)));
            for l in mine {
                let on = first.is_some_and(|f| std::ptr::eq(f, l));
                let k = usize::from(far(l.ends[1], from) < far(l.ends[0], from));
                let start = if on && nets.len() <= 2 {
                    tip
                } else {
                    l.ends[k]
                };
                line(start, l.ends[1 - k], 1.6, 255);
            }
        }
    }
}
