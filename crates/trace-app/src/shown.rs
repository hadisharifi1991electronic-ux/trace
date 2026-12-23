//! Which layers of each board are shown, kept between runs.

use crate::scene::{Layer, Slot};
use std::path::Path;

pub const STORE_KEY: &str = "layers_shown";
/// Boards remembered, the latest first.
const MOST: usize = 60;

/// By board: `slot=0` or `slot=1` for each layer.
#[derive(Default)]
pub struct Shown(Vec<(String, Vec<String>)>);

fn key(slot: Slot) -> String {
    format!("{slot:?}")
}

impl Shown {
    pub fn from_store(s: Option<String>) -> Shown {
        let line = |l: &str| {
            let mut it = l.split('\t');
            let path = it.next().filter(|p| !p.is_empty())?.to_string();
            Some((path, it.map(String::from).collect()))
        };
        Shown(s.unwrap_or_default().lines().filter_map(line).collect())
    }

    pub fn to_store(&self) -> String {
        let line = |(p, v): &(String, Vec<String>)| format!("{p}\t{}", v.join("\t"));
        self.0.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    pub fn note(&mut self, path: &Path, layers: impl Iterator<Item = (Slot, bool)>) {
        let path = path.display().to_string();
        let v = layers
            .map(|(s, on)| format!("{}={}", key(s), u8::from(on)))
            .collect();
        self.0.retain(|x| x.0 != path);
        self.0.insert(0, (path, v));
        self.0.truncate(MOST);
    }

    /// Shows and hides `layers` as they were left.
    pub fn apply(&self, path: &Path, layers: &mut [Layer]) {
        let path = path.display().to_string();
        let Some((_, v)) = self.0.iter().find(|x| x.0 == path) else {
            return;
        };
        for l in layers {
            let k = key(l.slot);
            let was = v.iter().find_map(|e| e.strip_prefix(k.as_str()));
            match was {
                Some("=1") => l.visible = true,
                Some("=0") => l.visible = false,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_come_back_as_they_were_left() {
        let layer = |slot, visible| Layer {
            slot,
            name: String::new(),
            color: [0; 3],
            visible,
            count: 0,
        };
        let mut s = Shown::default();
        let (a, b) = (Path::new("a b.tracepcb"), Path::new("b.PcbDoc"));
        s.note(
            a,
            [(Slot::Copper(1), false), (Slot::Mechanical, true)].into_iter(),
        );
        s.note(b, std::iter::empty());
        let s = Shown::from_store(Some(s.to_store()));
        let mut l = [
            layer(Slot::Copper(1), true),
            layer(Slot::Copper(10), true),
            layer(Slot::Mechanical, false),
        ];
        s.apply(b, &mut l);
        assert_eq!(l.each_ref().map(|l| l.visible), [true, true, false]);
        s.apply(a, &mut l);
        assert_eq!(l.each_ref().map(|l| l.visible), [false, true, true]);
    }
}
