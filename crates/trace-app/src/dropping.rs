//! The Via and Pad tools: click to put a via, a pad of no part, or a
//! mounting hole on the board.

use crate::scene::{Geom, Scene, Source};
use eframe::egui::{self, RichText};
use trace_core::edit::Edit;
use trace_core::{Fab, LayerRef, Length, Pad, PadShape, Point, Via};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PadKind {
    /// On the current outer layer.
    Surface,
    Through,
    /// A bare hole, with no copper.
    Hole,
}

impl PadKind {
    const ALL: [PadKind; 3] = [PadKind::Surface, PadKind::Through, PadKind::Hole];

    pub fn label(self) -> &'static str {
        match self {
            PadKind::Surface => "Surface pad",
            PadKind::Through => "Through-hole pad",
            PadKind::Hole => "Mounting hole",
        }
    }
}

pub struct Dropping {
    /// The net typed in; empty takes the net of what is under the click,
    /// else the selected net.
    pub net: String,
    /// Copper layers the via joins; the second past the last is the bottom.
    pub from: u8,
    pub to: u8,
    pub kind: PadKind,
    pub size: [f64; 2],
    pub hole: f64,
    /// A mounting hole's drill.
    pub mount: f64,
    pub shape: PadShape,
    pub rotation: f64,
    pub name: String,
}

impl Default for Dropping {
    fn default() -> Self {
        Dropping {
            net: String::new(),
            from: 0,
            to: u8::MAX,
            kind: PadKind::Surface,
            size: [60.0, 60.0],
            hole: 35.0,
            mount: 126.0,
            shape: PadShape::Round,
            rotation: 0.0,
            name: "1".into(),
        }
    }
}

/// The name after `n`: 1 gives 2, A7 gives A8, GND stays.
fn next_name(n: &str) -> String {
    let stem = n.trim_end_matches(|c: char| c.is_ascii_digit());
    match n[stem.len()..].parse::<u32>() {
        Ok(k) => format!("{stem}{}", k + 1),
        Err(_) => n.to_string(),
    }
}

fn number(ui: &mut egui::Ui, label: &str, v: &mut f64, lo: f64) {
    ui.label(label);
    ui.add(
        egui::DragValue::new(v)
            .speed(0.5)
            .range(lo..=1000.0)
            .suffix(" mil"),
    );
}

impl Dropping {
    /// Where a click at `p` puts a via or pad: `snapped` (a pad, a via, a
    /// track's end, or the grid), or, on a track, the track's middle line.
    pub fn place(scene: &Scene, p: [f32; 2], snapped: [f32; 2], hit: Option<usize>) -> [f64; 2] {
        let at = snapped.map(|v| v as f64);
        let Some(Geom::Seg { x1, y1, x2, y2, w }) = hit
            .map(|i| &scene.prims[i])
            .filter(|p| matches!(p.source, Source::Track(_)))
            .map(|p| p.geom)
        else {
            return at;
        };
        let [x1, y1, x2, y2] = [x1, y1, x2, y2].map(|v| v as f64);
        let (dx, dy) = (x2 - x1, y2 - y1);
        let l2 = dx * dx + dy * dy;
        if l2 < 1e-9 {
            return at;
        }
        // The grid point when it is on the track, else as near as it comes.
        let foot = |q: [f64; 2]| {
            let t = (((q[0] - x1) * dx + (q[1] - y1) * dy) / l2).clamp(0.0, 1.0);
            [x1 + t * dx, y1 + t * dy]
        };
        let near = (p[0] as f64 - at[0]).hypot(p[1] as f64 - at[1]);
        let f = foot(at);
        if (f[0] - at[0]).hypot(f[1] - at[1]) > (w as f64).max(near) {
            return foot(p.map(|v| v as f64));
        }
        f
    }

    /// The net a click gets: the one typed, else the one found there.
    pub fn net_for(&self, scene: &Scene, found: Option<u32>) -> Result<Option<u32>, String> {
        let typed = self.net.trim();
        if typed.is_empty() {
            return Ok(found);
        }
        trace_core::stitch::net_named(&scene.board, typed)
            .map(Some)
            .ok_or_else(|| format!("No net called \u{201c}{typed}\u{201d}."))
    }

    /// The via's edit, with a pad of `d` and a drill of `h` mil.
    pub fn via(
        &self,
        scene: &Scene,
        at: [f64; 2],
        net: Option<u32>,
        d: f64,
        h: f64,
    ) -> Result<Edit, String> {
        let last = scene.copper_count.saturating_sub(1);
        let (from, to) = (self.from.min(last), self.to.min(last));
        if from == to {
            return Err("A via joins two copper layers.".into());
        }
        if h >= d {
            return Err("A via's hole must be smaller than its pad.".into());
        }
        Ok(Edit::InsertVia {
            index: scene.board.geometry.vias.len(),
            via: Via {
                net,
                from_layer: from.min(to),
                to_layer: from.max(to),
                at: Point::mil(at[0], at[1]),
                diameter: Length::from_mil(d),
                hole: Length::from_mil(h),
                rings: Vec::new(),
                fab: Fab::default(),
            },
        })
    }

    /// The pad a click puts at `at`; `bottom` when the current layer is.
    pub fn pad(&self, at: [f64; 2], net: Option<u32>, bottom: Option<u8>) -> Result<Pad, String> {
        let mil = Length::from_mil;
        let (hole, size) = match self.kind {
            PadKind::Surface => (0.0, self.size),
            PadKind::Through => (self.hole, self.size),
            PadKind::Hole => (self.mount, [self.mount; 2]),
        };
        let bare = self.kind == PadKind::Hole;
        if self.kind == PadKind::Through && hole >= size[0].min(size[1]) {
            return Err("The hole must be smaller than the pad.".into());
        }
        Ok(Pad {
            layer: match self.kind {
                PadKind::Surface => LayerRef::Copper(bottom.unwrap_or(0)),
                _ => LayerRef::AllCopper,
            },
            net: net.filter(|_| !bare),
            component: None,
            name: if bare {
                "MH".into()
            } else {
                self.name.trim().into()
            },
            at: Point::mil(at[0], at[1]),
            size_x: mil(size[0]),
            size_y: mil(size[1]),
            hole: mil(hole),
            shape: if bare { PadShape::Round } else { self.shape },
            rotation_deg: if bare { 0.0 } else { self.rotation },
            outline: Vec::new(),
            stack: Vec::new(),
            fab: Fab {
                unplated: bare,
                ..Fab::default()
            },
        })
    }

    pub fn placed_pad(&mut self) {
        if self.kind != PadKind::Hole {
            self.name = next_name(&self.name);
        }
    }

    fn net_box(&mut self, ui: &mut egui::Ui) {
        ui.label("Net");
        ui.add(
            egui::TextEdit::singleline(&mut self.net)
                .hint_text("from the copper there")
                .desired_width(150.0),
        );
    }

    /// Options of the Via tool.
    pub fn via_bar(
        &mut self,
        ui: &mut egui::Ui,
        layers: &[String],
        d: &mut f64,
        h: &mut f64,
        narrow: bool,
    ) {
        let next = |ui: &mut egui::Ui| {
            if narrow {
                ui.end_row();
            }
        };
        self.net_box(ui);
        next(ui);
        number(ui, "Pad", d, 4.0);
        number(ui, "Hole", h, 2.0);
        next(ui);
        let last = (layers.len().max(1) - 1) as u8;
        for (label, id, v) in [
            ("From", "drop_from", &mut self.from),
            ("To", "drop_to", &mut self.to),
        ] {
            ui.label(label);
            let shown = layers.get((*v).min(last) as usize).cloned();
            egui::ComboBox::from_id_salt(id)
                .width(80.0)
                .selected_text(shown.unwrap_or_default())
                .show_ui(ui, |ui| {
                    for (i, l) in layers.iter().enumerate() {
                        ui.selectable_value(v, i as u8, l);
                    }
                });
        }
        next(ui);
        ui.label(RichText::new("Click to place. Esc ends.").weak());
    }

    /// Options of the Pad tool.
    pub fn pad_bar(&mut self, ui: &mut egui::Ui, narrow: bool) {
        let next = |ui: &mut egui::Ui| {
            if narrow {
                ui.end_row();
            }
        };
        egui::ComboBox::from_id_salt("drop_kind")
            .width(130.0)
            .selected_text(self.kind.label())
            .show_ui(ui, |ui| {
                for k in PadKind::ALL {
                    ui.selectable_value(&mut self.kind, k, k.label());
                }
            });
        next(ui);
        if self.kind == PadKind::Hole {
            number(ui, "Hole", &mut self.mount, 5.0);
            next(ui);
            ui.label("Screw");
            for (name, mm) in [("M2", 2.2), ("M2.5", 2.7), ("M3", 3.2), ("M4", 4.3)] {
                let mil = mm / 0.0254;
                let on = (self.mount - mil).abs() < 1.0;
                if ui.selectable_label(on, name).clicked() {
                    self.mount = mil;
                }
            }
            next(ui);
            ui.label(RichText::new("Click to place. Esc ends.").weak());
            return;
        }
        ui.label("Name");
        ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(50.0));
        next(ui);
        self.net_box(ui);
        next(ui);
        let [x, y] = &mut self.size;
        number(ui, "X", x, 2.0);
        number(ui, "Y", y, 2.0);
        next(ui);
        if self.kind == PadKind::Through {
            number(ui, "Hole", &mut self.hole, 2.0);
        }
        egui::ComboBox::from_id_salt("drop_shape")
            .width(90.0)
            .selected_text(shape_name(self.shape))
            .show_ui(ui, |ui| {
                for s in SHAPES {
                    ui.selectable_value(&mut self.shape, s, shape_name(s));
                }
            });
        next(ui);
        ui.label(RichText::new("Click to place, Space turns it. Esc ends.").weak());
    }
}

pub const SHAPES: [PadShape; 3] = [PadShape::Round, PadShape::Rect, PadShape::Octagon];

pub fn shape_name(s: PadShape) -> &'static str {
    match s {
        PadShape::Round => "Round",
        PadShape::Rect => "Rectangle",
        PadShape::Octagon => "Octagon",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_count_up() {
        for (a, b) in [("1", "2"), ("A9", "A10"), ("GND", "GND"), ("", "")] {
            assert_eq!(next_name(a), b);
        }
    }

    #[test]
    fn a_mounting_hole_is_bare() {
        let d = Dropping {
            kind: PadKind::Hole,
            ..Dropping::default()
        };
        let p = d.pad([10.0, 20.0], Some(3), None).unwrap();
        assert!(p.fab.unplated && p.net.is_none() && p.component.is_none());
        assert_eq!(p.size_x, p.hole);
        let d = Dropping {
            kind: PadKind::Through,
            hole: 70.0,
            ..Dropping::default()
        };
        assert!(d.pad([0.0, 0.0], None, None).is_err());
    }
}
