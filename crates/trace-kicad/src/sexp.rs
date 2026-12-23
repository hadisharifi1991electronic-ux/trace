//! KiCad's text files: nested lists in brackets. A file of tens of
//! megabytes is read one top-level list at a time, so its tree is never
//! whole in memory.

use std::borrow::Cow;

#[derive(Clone, Debug)]
pub enum Node<'a> {
    /// A word, and whether it stood in quotes.
    Atom(&'a str, bool),
    List(Vec<Node<'a>>),
}

impl<'a> Node<'a> {
    pub fn items(&self) -> &[Node<'a>] {
        match self {
            Node::List(v) => v,
            Node::Atom(..) => &[],
        }
    }

    /// The first word of a list.
    pub fn name(&self) -> &'a str {
        match self.items().first() {
            Some(Node::Atom(s, _)) => s,
            _ => "",
        }
    }

    /// The first list inside called `name`.
    pub fn get(&self, name: &str) -> Option<&Node<'a>> {
        self.items().iter().find(|n| n.name() == name)
    }

    pub fn all<'b>(&'b self, name: &'b str) -> impl Iterator<Item = &'b Node<'a>> + 'b {
        self.items().iter().filter(move |n| n.name() == name)
    }

    /// Item `i` as text (0 is the list's name), escapes undone.
    pub fn text(&self, i: usize) -> Option<Cow<'a, str>> {
        match self.items().get(i)? {
            Node::Atom(s, true) if s.contains('\\') => Some(Cow::Owned(unescape(s))),
            Node::Atom(s, _) => Some(Cow::Borrowed(s)),
            Node::List(_) => None,
        }
    }

    pub fn num(&self, i: usize) -> Option<f64> {
        match self.items().get(i)? {
            Node::Atom(s, _) => s.parse().ok().filter(|v: &f64| v.is_finite()),
            Node::List(_) => None,
        }
    }

    /// The number of the list `name` inside.
    pub fn value(&self, name: &str) -> Option<f64> {
        self.get(name)?.num(1)
    }

    pub fn string(&self, name: &str) -> Option<String> {
        self.get(name)?.text(1).map(Cow::into_owned)
    }

    /// Two numbers of the list `name` inside, as a point.
    pub fn xy(&self, name: &str) -> Option<[f64; 2]> {
        self.get(name)?.pair()
    }

    /// This list's first two numbers.
    pub fn pair(&self) -> Option<[f64; 2]> {
        Some([self.num(1)?, self.num(2)?])
    }

    /// Whether the word stands in the list by itself, unquoted.
    pub fn has(&self, word: &str) -> bool {
        (self.items().iter().skip(1)).any(|n| matches!(n, Node::Atom(s, false) if *s == word))
    }

    /// A setting written `name`, `(name)` or `(name yes)`.
    pub fn flag(&self, name: &str) -> bool {
        self.has(name)
            || self
                .get(name)
                .is_some_and(|n| !matches!(n.text(1).as_deref(), Some("no" | "none" | "false")))
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => {}
            Some('t') => out.push('\t'),
            Some(c) => out.push(c),
            None => out.push('\\'),
        }
    }
    out
}

pub struct Reader<'a> {
    text: &'a str,
    at: usize,
}

/// Lists deeper than this are not a KiCad file's.
const DEEPEST: usize = 200;

impl<'a> Reader<'a> {
    /// Opens the file's one list and checks its name (one of `names`).
    pub fn open(text: &'a str, names: &[&str]) -> Result<Reader<'a>, String> {
        let mut r = Reader { text, at: 0 };
        r.space();
        if r.byte() != Some(b'(') {
            return Err("not a KiCad file".into());
        }
        r.at += 1;
        match r.node(0)? {
            Some(Node::Atom(s, _)) if names.contains(&s) => Ok(r),
            Some(Node::Atom(s, _)) => Err(format!("a KiCad '{s}' file, not {}", names[0])),
            _ => Err("not a KiCad file".into()),
        }
    }

    /// The next item of the list, `None` at its end.
    pub fn step(&mut self) -> Result<Option<Node<'a>>, String> {
        self.node(0)
    }

    /// The whole file as one list.
    pub fn whole(text: &'a str, names: &[&'a str]) -> Result<Node<'a>, String> {
        let mut r = Reader::open(text, names)?;
        let mut v = vec![Node::Atom(names[0], false)];
        while let Some(n) = r.step()? {
            v.push(n);
        }
        Ok(Node::List(v))
    }

    fn byte(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while self
            .byte()
            .is_some_and(|c| c.is_ascii_whitespace() || c == 0xEF || c == 0xBB || c == 0xBF)
        {
            self.at += 1;
        }
    }

    fn node(&mut self, deep: usize) -> Result<Option<Node<'a>>, String> {
        self.space();
        let Some(c) = self.byte() else {
            return Err("the file ends too early".into());
        };
        match c {
            b')' => {
                self.at += 1;
                Ok(None)
            }
            b'(' => {
                if deep > DEEPEST {
                    return Err("lists nested too deep".into());
                }
                self.at += 1;
                let mut v = Vec::new();
                while let Some(n) = self.node(deep + 1)? {
                    v.push(n);
                }
                v.shrink_to_fit();
                Ok(Some(Node::List(v)))
            }
            b'"' => {
                let from = self.at + 1;
                self.at = from;
                loop {
                    match self.byte() {
                        None => return Err("a text without its closing quote".into()),
                        Some(b'"') => break,
                        Some(b'\\') => self.at += 2,
                        Some(_) => self.at += 1,
                    }
                }
                let s = &self.text[from..self.at];
                self.at += 1;
                Ok(Some(Node::Atom(s, true)))
            }
            _ => {
                let from = self.at;
                while self
                    .byte()
                    .is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'(' | b')' | b'"'))
                {
                    self.at += 1;
                }
                Ok(Some(Node::Atom(&self.text[from..self.at], false)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_words_and_texts() {
        let t = "(kicad_pcb (net 3 \"a \\\"b\\\"\") (hide yes) locked (at 1.5 -2))";
        let n = Reader::whole(t, &["kicad_pcb"]).unwrap();
        assert_eq!(n.get("net").unwrap().num(1), Some(3.0));
        assert_eq!(n.get("net").unwrap().text(2).unwrap(), "a \"b\"");
        assert!(n.flag("hide") && n.flag("locked") && !n.flag("at2"));
        assert_eq!(n.xy("at"), Some([1.5, -2.0]));
    }

    #[test]
    fn broken_files_are_told_not_panicked_on() {
        for t in [
            "",
            "PK",
            "(",
            "()",
            "(kicad_pcb",
            "(kicad_pcb (a",
            "(kicad_pcb \"x",
            "(kicad_pcb \"x\\",
            "(kicad_sch)",
        ] {
            assert!(Reader::whole(t, &["kicad_pcb"]).is_err(), "{t}");
        }
        let deep = "(kicad_pcb".to_string() + &"(".repeat(100_000);
        assert!(Reader::whole(&deep, &["kicad_pcb"]).is_err());
    }
}
