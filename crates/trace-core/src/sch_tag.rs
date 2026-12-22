//! Changing how a placed port or power port is drawn.

use crate::schematic::{Drawing, Pt, Rgb, TagKind};

impl Drawing {
    /// Whether something but tag `t` connects at `p`: a pin, a wire, a
    /// bus, a signal harness or another tag.
    pub fn end_used(&self, t: usize, p: Pt) -> bool {
        let near = |q: Pt| (q[0] - p[0]).hypot(q[1] - p[1]) < 0.5;
        let on = |w: &Vec<Pt>| crate::sch_tidy::touches(w, p);
        self.pins.iter().any(|q| near(q.at))
            || self.wires.iter().any(on)
            || self.buses.iter().any(on)
            || self.signal_harnesses.iter().any(on)
            || (self.tags.iter().enumerate()).any(|(i, g)| i != t && g.at.iter().any(|&q| near(q)))
    }

    /// Draws tag `t` anew as `g` (one tag with its shapes and name): the
    /// tag keeps its number, the drawing its colours and the name its font.
    pub fn redraw_tag(&mut self, t: usize, g: &Drawing) {
        let (Some(old), Some(new)) = (self.tags.get(t).cloned(), g.tags.first()) else {
            return;
        };
        let me = Some(t as u32);
        let first = self.shapes.iter().position(|s| s.tag == me);
        let was = first.map(|i| self.shapes[i].clone());
        self.shapes.retain(|s| s.tag != me);
        let at = first.unwrap_or(self.shapes.len());
        let drawn = g.shapes.iter().cloned().map(|mut s| {
            s.tag = me;
            if let Some(w) = &was {
                s.stroke = w.stroke;
                s.fill = s.fill.and(w.fill.or(s.fill));
            }
            s
        });
        self.shapes.splice(at..at, drawn.collect::<Vec<_>>());

        let old_text = old.graphic.filter(|&i| (i as usize) < self.texts.len());
        let new_text = new.graphic.and_then(|i| g.texts.get(i as usize)).cloned();
        let graphic = match (old_text, new_text) {
            (Some(i), Some(mut x)) => {
                let w = &self.texts[i as usize];
                (x.size, x.color, x.bold, x.italic) = (w.size, w.color, w.bold, w.italic);
                self.texts[i as usize] = x;
                Some(i)
            }
            (None, Some(mut x)) => {
                if let Some(c) = was.and_then(|w| w.stroke) {
                    x.color = c;
                }
                self.texts.push(x);
                Some(self.texts.len() as u32 - 1)
            }
            (Some(i), None) => {
                // Hidden: the texts after it move up, and what names them.
                let keep: Vec<bool> = (0..self.texts.len()).map(|k| k != i as usize).collect();
                self.tags[t].graphic = None;
                self.retain_texts(&keep);
                None
            }
            (None, None) => None,
        };
        let tag = &mut self.tags[t];
        tag.graphic = graphic;
        tag.text = new.text.clone();
        tag.at = new.at.clone();
        let mut near = old.at;
        near.extend(new.at.iter().copied());
        self.fix_junctions(&near);
        self.connect();
    }

    /// Sets the text size and colour of tag `t`'s name. A power port's
    /// symbol takes the colour too: Altium gives it one for both.
    pub fn style_tag(&mut self, t: usize, size: Option<f64>, color: Option<Rgb>) {
        let Some(tag) = self.tags.get(t) else {
            return;
        };
        let power = tag.kind == TagKind::Power;
        if let Some(x) = tag.graphic.and_then(|g| self.texts.get_mut(g as usize)) {
            x.size = size.unwrap_or(x.size);
            x.color = color.unwrap_or(x.color);
        }
        if let Some(c) = color.filter(|_| power) {
            for s in self.shapes.iter_mut().filter(|s| s.tag == Some(t as u32)) {
                s.stroke = s.stroke.and(Some(c));
                s.fill = s.fill.and(Some(c));
            }
        }
    }
}
