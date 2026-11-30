//! Finding text in the scrollback.
//!
//! A query has four switches: match case, whole word, regular expression and hex bytes.
//! All of them compile to one regular expression that runs on the text as shown
//! (colors removed). Hex bytes match both the normal view (printable bytes as
//! characters, the others as `\xNN`) and the hex dump view (`de ad be ef`).

use regex::{Regex, RegexBuilder};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    pub hex: bool,
}

impl Query {
    /// Short flag list for the search bar, e.g. "Aa W .* hex".
    pub fn flags(&self) -> String {
        let mut v = Vec::new();
        if self.case {
            v.push("Aa");
        }
        if self.word {
            v.push("word");
        }
        if self.regex {
            v.push(".*");
        }
        if self.hex {
            v.push("hex");
        }
        v.join(" ")
    }
}

/// "de ad be ef", "dead beef", "0xde 0xad", "DE:AD" -> bytes
pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let mut digits = String::new();
    for tok in s.split(|c: char| c.is_whitespace() || c == ',' || c == ':' || c == '-') {
        let t = tok.trim_start_matches("0x").trim_start_matches("0X");
        if t.is_empty() {
            continue;
        }
        if !t.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("not hex: {tok}"));
        }
        if t.len() % 2 == 1 {
            if t.len() == 1 {
                digits.push('0');
            } else {
                return Err(format!("odd number of hex digits: {tok}"));
            }
        }
        digits.push_str(t);
    }
    if digits.is_empty() {
        return Err("no bytes".into());
    }
    (0..digits.len()).step_by(2).map(|i| u8::from_str_radix(&digits[i..i + 2], 16).map_err(|e| e.to_string())).collect()
}

fn byte_view(b: u8) -> String {
    match b {
        0x20..=0x7e => regex::escape(&(b as char).to_string()),
        b'\t' => "(?:\\t|\\\\t)".into(),
        _ => regex::escape(&format!("\\x{b:02x}")),
    }
}

pub fn compile(q: &Query) -> Result<Option<Regex>, String> {
    if q.text.is_empty() {
        return Ok(None);
    }
    let pat = if q.hex {
        let bytes = parse_hex(&q.text)?;
        let view: String = bytes.iter().map(|b| byte_view(*b)).collect();
        let dump = bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(r"\s+");
        // In the normal view text bytes are case sensitive; in the dump, hex digits are not.
        format!("(?:{view})|(?i:{dump})")
    } else if q.regex {
        q.text.clone()
    } else {
        regex::escape(&q.text)
    };
    let pat = if q.word && !q.hex { format!(r"\b(?:{pat})\b") } else { pat };
    RegexBuilder::new(&pat)
        .case_insensitive(!q.case && !q.hex)
        .size_limit(1 << 24)
        .build()
        .map(Some)
        .map_err(|e| e.to_string().lines().last().unwrap_or("bad regular expression").trim().to_string())
}

/// Matches in one line, as (start, end) character positions.
pub fn find_in(re: &Regex, text: &str) -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    let mut last_b = 0usize;
    let mut last_c = 0usize;
    for m in re.find_iter(text) {
        if m.start() == m.end() {
            continue;
        }
        let s = last_c + text[last_b..m.start()].chars().count();
        let e = s + text[m.start()..m.end()].chars().count();
        v.push((s, e));
        last_b = m.end();
        last_c = e;
    }
    v
}

/// One match: absolute line number (counted since start) and character range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub line: u64,
    pub start: usize,
    pub end: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, f: impl FnOnce(&mut Query)) -> Regex {
        let mut q = Query { text: text.into(), ..Default::default() };
        f(&mut q);
        compile(&q).unwrap().unwrap()
    }

    #[test]
    fn text_case_word() {
        let re = q("err", |_| {});
        assert_eq!(find_in(&re, "ERR, error, Err"), vec![(0, 3), (5, 8), (12, 15)]);
        let re = q("err", |q| q.case = true);
        assert_eq!(find_in(&re, "ERR, error, err"), vec![(5, 8), (12, 15)]);
        let re = q("err", |q| q.word = true);
        assert_eq!(find_in(&re, "ERR, error, err"), vec![(0, 3), (12, 15)]);
        let re = q("a.b", |_| {});
        assert!(find_in(&re, "axb").is_empty());
    }

    #[test]
    fn regex_and_unicode_positions() {
        let re = q(r"t=\d+", |q| q.regex = true);
        assert_eq!(find_in(&re, "état t=25 t=3"), vec![(5, 9), (10, 13)]);
        let mut bad = Query { text: "(".into(), regex: true, ..Default::default() };
        assert!(compile(&bad).is_err());
        bad.regex = false;
        assert!(compile(&bad).is_ok());
    }

    #[test]
    fn hex_bytes() {
        assert_eq!(parse_hex("de ad 0xBE,ef").unwrap(), vec![0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(parse_hex("deadbeef").unwrap(), vec![0xde, 0xad, 0xbe, 0xef]);
        assert!(parse_hex("xyz").is_err());
        let re = q("4f 4b 0d", |q| q.hex = true);
        assert_eq!(find_in(&re, "OK\\x0d"), vec![(0, 6)]);
        assert_eq!(find_in(&re, "00000000  4F 4B 0D 0a"), vec![(10, 18)]);
        let re = q("01 02", |q| q.hex = true);
        assert_eq!(find_in(&re, "\\x01\\x02"), vec![(0, 8)]);
    }
}

/// Show only lines matching `show`, and/or hide lines matching `hide` (display only; logs keep everything).
#[derive(Debug, Clone, Default)]
pub struct LineFilter {
    pub show: Option<Regex>,
    pub hide: Option<Regex>,
}

impl LineFilter {
    pub fn active(&self) -> bool {
        self.show.is_some() || self.hide.is_some()
    }
    /// autocom's own notes and baud lines always pass.
    pub fn pass(&self, plain: &str) -> bool {
        if plain.contains("[autocom] ") || plain.contains("[AUTOBAUD: ") {
            return true;
        }
        self.show.as_ref().is_none_or(|r| r.is_match(plain)) && !self.hide.as_ref().is_some_and(|r| r.is_match(plain))
    }
}

/// A user filter pattern: a regular expression, case-insensitive unless it has capitals
/// (or starts with "(?-i)").
pub fn filter_regex(p: &str) -> Result<Option<Regex>, String> {
    let p = p.trim();
    if p.is_empty() {
        return Ok(None);
    }
    let smart_case = !p.chars().any(|c| c.is_uppercase());
    RegexBuilder::new(p).case_insensitive(smart_case).build().map(Some).map_err(|e| e.to_string().lines().last().unwrap_or("bad regular expression").trim().to_string())
}
