//! The way ahead: while a track is routed, a clear way from the cursor to
//! the far end of the connection is looked for in the background and drawn
//! as a ghost. G takes it.

use crate::router::Router;
use eframe::egui;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use trace_core::autoroute::{copper_at, routing_layers, way_on, Rest};
use trace_core::route::Obstacles;
use trace_core::Board;

type P = [f64; 2];
/// Runs of points per layer, with a via between one and the next.
pub type Way = Vec<(u8, Vec<P>)>;

/// What of the board a search needs, gathered once per net and far end.
struct Base {
    obstacles: Arc<Obstacles>,
    net: u32,
    to: P,
    to_layers: Vec<u8>,
    layers: Vec<u8>,
    copper: u8,
    /// Centres and radii of the net's vias and pads.
    own: Vec<(P, f64)>,
}

#[derive(Default)]
pub struct Ahead {
    base: Option<Base>,
    running: Option<(Rest, Receiver<Option<Way>>)>,
    done: Option<(Rest, Option<Way>)>,
}

/// Where the route stands: `None` when there is nothing to look for.
fn tip(r: &Router) -> Option<(u32, P)> {
    let a = r.active.as_ref()?;
    let idle = a.lands || a.hit.is_some() || a.shove.is_some() || a.lanes.len() != 1;
    (!idle).then_some((a.net?, a.tip()))
}

impl Ahead {
    /// Looks on from the tip, when it moved and no search is running.
    pub fn tick(&mut self, r: &mut Router, board: &Board, to: Option<P>, ctx: &egui::Context) {
        if let Some((rest, rx)) = self.running.take() {
            match rx.try_recv() {
                Ok(way) => self.done = Some((rest, way)),
                Err(TryRecvError::Empty) => self.running = Some((rest, rx)),
                Err(TryRecvError::Disconnected) => self.done = Some((rest, None)),
            }
        }
        let (Some((net, from)), Some(to)) = (tip(r), to) else {
            self.done = None;
            return;
        };
        if self.running.is_some() {
            return;
        }
        let obstacles = r.shared(board);
        let same = |b: &Base| b.net == net && b.to == to && Arc::ptr_eq(&b.obstacles, &obstacles);
        if !self.base.as_ref().is_some_and(same) {
            let copper = board.stackup.copper_layers().count().max(1) as u8;
            let mut layers = routing_layers(board);
            // A track may already run on a layer that is mostly plane.
            for l in copper_at(board, net, to, &(0..copper).collect::<Vec<_>>()) {
                let track = |t: &trace_core::Track| {
                    t.net == Some(net) && t.layer == trace_core::LayerRef::Copper(l)
                };
                if !layers.contains(&l) && board.geometry.tracks.iter().any(track) {
                    layers.push(l);
                }
            }
            let g = &board.geometry;
            let vias = (g.vias.iter().filter(|v| v.net == Some(net)))
                .map(|v| ([v.at.x.mil(), v.at.y.mil()], v.diameter.mil() / 2.0));
            let pads = (g.pads.iter().filter(|p| p.net == Some(net))).map(|p| {
                let d = p.size_x.mil().hypot(p.size_y.mil());
                ([p.at.x.mil(), p.at.y.mil()], d / 2.0)
            });
            self.base = Some(Base {
                net,
                to,
                to_layers: copper_at(board, net, to, &layers),
                layers,
                copper,
                own: vias.chain(pads).collect(),
                obstacles,
            });
        }
        let (Some(b), Some(a)) = (&self.base, &r.active) else {
            return;
        };
        if b.to_layers.is_empty() {
            self.done = None;
            return;
        }
        let via = r.via_d;
        let own = (b.own.iter()).map(|(p, d)| (*p, d + via / 2.0 + r.clearance));
        let placed = a
            .via_shapes()
            .map(|(p, d, _)| (p, (d + via) / 2.0 + r.clearance));
        let mut layers = b.layers.clone();
        if !layers.contains(&a.layer()) {
            layers.push(a.layer());
        }
        let rest = Rest {
            net,
            from,
            layer: a.layer(),
            to,
            to_layers: b.to_layers.clone(),
            layers,
            copper: b.copper,
            width: r.current_width(),
            clearance: r.clearance,
            via,
            keep: own.chain(placed).collect(),
        };
        if self.done.as_ref().is_some_and(|d| d.0 == rest) {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let (o, job, ctx) = (b.obstacles.clone(), rest.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(way_on(&o, &job));
            ctx.request_repaint();
        });
        self.running = Some((rest, rx));
    }

    /// The last way found, and whether it starts where the tip is now.
    pub fn shown(&self, r: &Router) -> Option<(&Way, bool)> {
        let (net, from) = tip(r)?;
        let (rest, way) = self.done.as_ref()?;
        let way = way.as_ref().filter(|_| rest.net == net)?;
        Some((way, rest.from == from && self.running.is_none()))
    }

    /// No way was found from where the tip is now.
    pub fn stuck(&self, r: &Router) -> bool {
        let here = tip(r).map(|t| t.1);
        (self.done.as_ref()).is_some_and(|d| d.1.is_none() && Some(d.0.from) == here)
            && self.running.is_none()
    }

    /// The way from the tip, to be placed.
    pub fn take(&mut self, r: &Router) -> Option<Way> {
        let ready = self.shown(r).is_some_and(|s| s.1);
        self.done.take_if(|_| ready)?.1
    }
}

/// Its length, mil, and how many vias it has.
pub fn size(way: &Way) -> (f64, usize) {
    let run = |r: &Vec<P>| -> f64 {
        (r.windows(2))
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum()
    };
    (
        way.iter().map(|w| run(&w.1)).sum(),
        way.len().saturating_sub(1),
    )
}
