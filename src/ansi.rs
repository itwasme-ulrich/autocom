//! Small ANSI helpers: color specs to SGR, stripping escapes, SGR to ratatui styles.

use anyhow::{bail, Result};
use ratatui::style::{Color, Modifier, Style};

pub const RESET: &str = "\x1b[0m";
pub const DIM: &str = "\x1b[2m";

/// "bold red", "bright-cyan", "black on-yellow", "dim", "underline green" -> SGR escape.
pub fn parse_color_spec(spec: &str) -> Result<String> {
    let mut codes: Vec<String> = Vec::new();
    for word in spec.split_whitespace() {
        let w = word.to_ascii_lowercase();
        let (bg, name) = match w.strip_prefix("on-") {
            Some(n) => (true, n.to_string()),
            None => (false, w.clone()),
        };
        let code = match name.as_str() {
            "bold" if !bg => "1".to_string(),
            "dim" if !bg => "2".to_string(),
            "italic" if !bg => "3".to_string(),
            "underline" if !bg => "4".to_string(),
            "reverse" if !bg => "7".to_string(),
            _ => {
                let (bright, base) = match name.strip_prefix("bright-") {
                    Some(b) => (true, b),
                    None => (false, name.as_str()),
                };
                let idx = match base {
                    "black" => 0,
                    "red" => 1,
                    "green" => 2,
                    "yellow" => 3,
                    "blue" => 4,
                    "magenta" => 5,
                    "cyan" => 6,
                    "white" => 7,
                    "gray" | "grey" => {
                        if bg {
                            100
                        } else {
                            90
                        }
                    }
                    _ => bail!("unknown color word {word:?}"),
                };
                if idx >= 90 {
                    idx.to_string()
                } else {
                    let base_code = match (bg, bright) {
                        (false, false) => 30,
                        (false, true) => 90,
                        (true, false) => 40,
                        (true, true) => 100,
                    };
                    (base_code + idx).to_string()
                }
            }
        };
        codes.push(code);
    }
    if codes.is_empty() {
        bail!("empty color");
    }
    Ok(format!("\x1b[{}m", codes.join(";")))
}

/// Remove every escape sequence (CSI, OSC, two-byte ESC x).
pub fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('[') => {
                for c in it.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' {
                        it.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn color_256(n: u8) -> Color {
    Color::Indexed(n)
}

fn basic(idx: u8, bright: bool) -> Color {
    match (idx, bright) {
        (0, false) => Color::Black,
        (1, false) => Color::Red,
        (2, false) => Color::Green,
        (3, false) => Color::Yellow,
        (4, false) => Color::Blue,
        (5, false) => Color::Magenta,
        (6, false) => Color::Cyan,
        (7, false) => Color::Gray,
        (0, true) => Color::DarkGray,
        (1, true) => Color::LightRed,
        (2, true) => Color::LightGreen,
        (3, true) => Color::LightYellow,
        (4, true) => Color::LightBlue,
        (5, true) => Color::LightMagenta,
        (6, true) => Color::LightCyan,
        _ => Color::White,
    }
}

fn apply_sgr(style: Style, params: &str) -> Style {
    let mut st = style;
    let nums: Vec<u16> = if params.is_empty() {
        vec![0]
    } else {
        params.split([';', ':']).map(|p| p.parse().unwrap_or(0)).collect()
    };
    let mut i = 0;
    while i < nums.len() {
        let n = nums[i];
        match n {
            0 => st = Style::default(),
            1 => st = st.add_modifier(Modifier::BOLD),
            2 => st = st.add_modifier(Modifier::DIM),
            3 => st = st.add_modifier(Modifier::ITALIC),
            4 => st = st.add_modifier(Modifier::UNDERLINED),
            5 | 6 => st = st.add_modifier(Modifier::SLOW_BLINK),
            7 => st = st.add_modifier(Modifier::REVERSED),
            9 => st = st.add_modifier(Modifier::CROSSED_OUT),
            21 | 22 => st = st.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => st = st.remove_modifier(Modifier::ITALIC),
            24 => st = st.remove_modifier(Modifier::UNDERLINED),
            25 => st = st.remove_modifier(Modifier::SLOW_BLINK),
            27 => st = st.remove_modifier(Modifier::REVERSED),
            29 => st = st.remove_modifier(Modifier::CROSSED_OUT),
            30..=37 => st = st.fg(basic((n - 30) as u8, false)),
            39 => st.fg = None,
            40..=47 => st = st.bg(basic((n - 40) as u8, false)),
            49 => st.bg = None,
            90..=97 => st = st.fg(basic((n - 90) as u8, true)),
            100..=107 => st = st.bg(basic((n - 100) as u8, true)),
            38 | 48 => {
                let is_fg = n == 38;
                match nums.get(i + 1) {
                    Some(5) => {
                        if let Some(&c) = nums.get(i + 2) {
                            let col = color_256(c as u8);
                            st = if is_fg { st.fg(col) } else { st.bg(col) };
                        }
                        i += 2;
                    }
                    Some(2) => {
                        if let (Some(&r), Some(&g), Some(&b)) = (nums.get(i + 2), nums.get(i + 3), nums.get(i + 4)) {
                            let col = Color::Rgb(r as u8, g as u8, b as u8);
                            st = if is_fg { st.fg(col) } else { st.bg(col) };
                        }
                        i += 4;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        i += 1;
    }
    st
}

/// Split a string with SGR escapes into (text, style) runs. Non-SGR escapes are dropped.
pub fn to_runs(s: &str) -> Vec<(String, Style)> {
    let mut runs: Vec<(String, Style)> = Vec::new();
    let mut style = Style::default();
    let mut cur = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            cur.push(c);
            continue;
        }
        if it.peek() == Some(&'[') {
            it.next();
            let mut params = String::new();
            let mut fin = '\0';
            for c in it.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    fin = c;
                    break;
                }
                params.push(c);
            }
            if fin == 'm' {
                if !cur.is_empty() {
                    runs.push((std::mem::take(&mut cur), style));
                }
                style = apply_sgr(style, &params);
            }
        } else if it.peek() == Some(&']') {
            // OSC: skip to BEL or ESC \
            while let Some(c) = it.next() {
                if c == '\x07' {
                    break;
                }
                if c == '\x1b' {
                    it.next();
                    break;
                }
            }
        } else {
            it.next();
        }
    }
    if !cur.is_empty() {
        runs.push((cur, style));
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec() {
        assert_eq!(parse_color_spec("bold red").unwrap(), "\x1b[1;31m");
        assert_eq!(parse_color_spec("bright-cyan on-blue").unwrap(), "\x1b[96;44m");
        assert_eq!(parse_color_spec("gray").unwrap(), "\x1b[90m");
        assert!(parse_color_spec("pink").is_err());
    }

    #[test]
    fn strip_and_runs() {
        let s = "\x1b[31mred\x1b[0m plain \x1b[2K\x1b]0;title\x07x";
        assert_eq!(strip(s), "red plain x");
        let r = to_runs(s);
        assert_eq!(r[0].0, "red");
        assert_eq!(r[0].1.fg, Some(Color::Red));
        assert_eq!(r[1].0, " plain x");
    }
}
