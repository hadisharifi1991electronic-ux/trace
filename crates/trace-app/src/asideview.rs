//! Tracks that step aside for parts being dragged, worked out beside the
//! drag and shown where they will go.

use crate::sinceview::bare;
use eframe::egui;
use std::sync::mpsc;
use trace_core::aside::{aside, Aside};
use trace_core::edit::Edit;
use trace_core::push::Pushed;
use trace_core::Board;

/// The board's state, and where the parts are: by how far, turned how much,
/// flipped, with or without their tracks.
pub type Key = (u64, [i64; 5]);

pub fn key(stamp: u64, c: &trace_core::select::Carry, flips: bool, tracks: bool) -> Key {
    let whole = |v: f64| (v * 1000.0).round() as i64;
    let at = [whole(c.by[0]), whole(c.by[1]), whole(c.deg)];
    (stamp, [at[0], at[1], at[2], flips as i64, tracks as i64])
}

#[derive(Default)]
pub struct AsideView {
    got: Option<(Key, Aside)>,
    job: Option<(Key, mpsc::Receiver<Aside>)>,
}

impl AsideView {
    /// Keeps up with the drag: one look at a time, always the latest place.
    pub fn keep(
        &mut self,
        ctx: &egui::Context,
        board: &Board,
        key: Key,
        edits: impl FnOnce() -> Vec<Edit>,
    ) {
        if let Some((k, rx)) = &self.job {
            match rx.try_recv() {
                Ok(a) => {
                    self.got = Some((*k, a));
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Not again for the same place.
                    self.got = Some((*k, Aside::default()));
                    self.job = None;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        if self.got.as_ref().is_some_and(|g| g.0 == key) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (board, edits, ctx) = (bare(board), edits(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(aside(&board, &edits));
            ctx.request_repaint();
        });
        self.job = Some((key, rx));
    }

    /// What goes, as last seen on this state of the board.
    pub fn shown(&self, stamp: u64) -> Option<&Pushed> {
        self.got
            .as_ref()
            .filter(|g| g.0 .0 == stamp)
            .map(|g| &g.1.pushed)
    }

    /// Nothing is being dragged.
    pub fn stop(&mut self) {
        (self.got, self.job) = (None, None);
    }

    /// The move's edits with what steps aside for it, and a word on that.
    pub fn take(&mut self, board: &Board, key: Key, mut edits: Vec<Edit>) -> (Vec<Edit>, String) {
        let known = self.got.take().filter(|g| g.0 == key).map(|g| g.1);
        self.job = None;
        let a = known.unwrap_or_else(|| aside(&bare(board), &edits));
        let (t, v) = a.pushed.counts();
        let left = a.left;
        edits.extend(a.edits);
        let many = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let what = match (t, v) {
            (0, 0) if left => {
                return (edits, ", the tracks there had no room to step aside".into())
            }
            (0, 0) => return (edits, String::new()),
            (t, 0) => many(t, "track"),
            (0, v) => many(v, "via"),
            (t, v) => format!("{} and {}", many(t, "track"), many(v, "via")),
        };
        let not = if left { ", some had no room to" } else { "" };
        (edits, format!(", {what} stepped aside{not}"))
    }
}
