//! Datasheet lookup for the selected part: its part number is searched
//! on the web in the background (with the system's `curl`, so Trace needs
//! no HTTP library) and the first results are listed as links; a click
//! opens one in the browser. Only the selected part is looked up, once.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Debug)]
pub struct Found {
    pub title: String,
    pub url: String,
}

type Answer = Result<Vec<Found>, String>;

#[derive(Default)]
pub struct Lookup {
    done: HashMap<String, Answer>,
    busy: Option<(String, Receiver<Answer>)>,
}

/// The part number to look up: the value or library name that looks like
/// one (letters and digits, no spaces, not a plain 10k / 22uF value).
pub fn part_number(value: &str, lib: &str) -> Option<String> {
    let plain = |s: &str| {
        let t = s.trim_end_matches(|c: char| "FHRΩfhr".contains(c));
        let t = t.trim_end_matches(|c: char| "pnuµmkKMG".contains(c));
        t.parse::<f64>().is_ok()
            || s.contains(|c: char| "pnuµmkKMR".contains(c)) && {
                let d: String = s
                    .chars()
                    .filter(|c| c.is_ascii_digit() || *c == '.')
                    .collect();
                d.len() + 2 >= s.len()
            }
    };
    [value, lib]
        .iter()
        .map(|s| s.trim())
        .find(|s| {
            s.len() >= 5
                && !s.contains(' ')
                && s.chars().any(|c| c.is_ascii_digit())
                && s.chars().any(|c| c.is_ascii_alphabetic())
                && !plain(s)
                && !s.eq_ignore_ascii_case("DNI")
        })
        .map(str::to_string)
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A browser search for the datasheet.
pub fn search_url(pn: &str) -> String {
    format!(
        "https://www.google.com/search?q={}",
        enc(&format!("{pn} datasheet pdf"))
    )
}

/// The results of DuckDuckGo's plain HTML page.
fn parse(html: &str) -> Vec<Found> {
    let mut out = Vec::new();
    for chunk in html.split("class=\"result__a\"").skip(1) {
        let Some(h) = chunk.split("href=\"").nth(1) else {
            continue;
        };
        let href = h.split('"').next().unwrap_or("").replace("&amp;", "&");
        let url = match href.split("uddg=").nth(1) {
            Some(u) => dec(u.split('&').next().unwrap_or("")),
            None => href.clone(),
        };
        let title_raw = chunk
            .split_once('>')
            .map(|x| x.1)
            .and_then(|t| t.split("</a>").next())
            .unwrap_or("");
        let mut title = String::new();
        let mut tag = false;
        for c in title_raw.chars() {
            match c {
                '<' => tag = true,
                '>' => tag = false,
                c if !tag => title.push(c),
                _ => {}
            }
        }
        let title = title
            .replace("&amp;", "&")
            .replace("&#x27;", "'")
            .replace("&quot;", "\"");
        if url.starts_with("http") && !out.iter().any(|f: &Found| f.url == url) {
            out.push(Found {
                title: title.trim().to_string(),
                url,
            });
        }
    }
    // Datasheets (PDFs, maker pages) first.
    out.sort_by_key(|f| {
        let u = f.url.to_lowercase();
        let t = f.title.to_lowercase();
        (!u.ends_with(".pdf") as u8) + (!(t.contains("datasheet") || u.contains("datasheet")) as u8)
    });
    out.truncate(6);
    out
}

fn fetch(pn: &str) -> Answer {
    let url = format!(
        "https://html.duckduckgo.com/html/?q={}",
        enc(&format!("{pn} datasheet"))
    );
    let mut cmd = std::process::Command::new("curl");
    cmd.args(["-sL", "--max-time", "20", "-A", "Mozilla/5.0", &url]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err("the search did not answer (offline?)".into());
    }
    let found = parse(&String::from_utf8_lossy(&out.stdout));
    if found.is_empty() {
        Err("nothing found".into())
    } else {
        Ok(found)
    }
}

impl Lookup {
    /// The results for `pn`, starting the search the first time.
    pub fn get(&mut self, pn: &str, ctx: &eframe::egui::Context) -> Option<&Answer> {
        if let Some((k, rx)) = &self.busy {
            if let Ok(r) = rx.try_recv() {
                let k = k.clone();
                self.done.insert(k, r);
                self.busy = None;
            }
        }
        if !self.done.contains_key(pn) && self.busy.as_ref().is_none_or(|(k, _)| k != pn) {
            let (tx, rx) = channel();
            let (p, c) = (pn.to_string(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(fetch(&p));
                c.request_repaint();
            });
            self.busy = Some((pn.to_string(), rx));
        }
        self.done.get(pn)
    }

    pub fn retry(&mut self, pn: &str) {
        self.done.remove(pn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_numbers_and_plain_values() {
        assert_eq!(
            part_number("TPS62913", "TPS62913RPUR").as_deref(),
            Some("TPS62913")
        );
        assert_eq!(part_number("100k", "RES").as_deref(), None);
        assert_eq!(
            part_number("22uF 10V X7S", "GRM188R61A226ME15").as_deref(),
            Some("GRM188R61A226ME15")
        );
        assert_eq!(part_number("4.99k", "R0402").as_deref(), None);
        assert_eq!(
            part_number("HTSW-106-08-G-D", "").as_deref(),
            Some("HTSW-106-08-G-D")
        );
    }

    #[test]
    fn duckduckgo_results_are_read() {
        let html = r#"<a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.ti.com%2Flit%2Fds%2Fsymlink%2Ftps62913.pdf&amp;rut=x">TPS62913 <b>datasheet</b></a>
<a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fshop&amp;rut=y">Buy it</a>"#;
        let f = parse(html);
        assert_eq!(f[0].url, "https://www.ti.com/lit/ds/symlink/tps62913.pdf");
        assert_eq!(f[0].title, "TPS62913 datasheet");
        assert_eq!(f.len(), 2);
    }
}
