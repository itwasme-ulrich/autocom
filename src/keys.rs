//! Keyboard handling: the command prefix and key -> bytes for the port.

use crate::config::{BackspaceMode, EnterMode};
use anyhow::{bail, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// "ctrl-t" -> 't'. Only Ctrl+letter prefixes are supported.
pub fn parse_prefix(s: &str) -> Result<char> {
    let l = s.trim().to_ascii_lowercase();
    let rest = l.strip_prefix("ctrl-").or_else(|| l.strip_prefix("ctrl+")).or_else(|| l.strip_prefix("c-")).or_else(|| l.strip_prefix('^'));
    match rest {
        Some(r) if r.len() == 1 && r.as_bytes()[0].is_ascii_lowercase() => Ok(r.as_bytes()[0] as char),
        _ => bail!("prefix must look like ctrl-t or ctrl-a, got {s:?}"),
    }
}

pub fn is_ctrl(k: &KeyEvent, c: char) -> bool {
    k.modifiers.contains(KeyModifiers::CONTROL) && matches!(k.code, KeyCode::Char(x) if x.to_ascii_lowercase() == c)
}

/// Bytes a key sends to the device in raw mode.
pub fn key_bytes(k: &KeyEvent, enter: EnterMode, bs: BackspaceMode) -> Vec<u8> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let mut v: Vec<u8> = match k.code {
        KeyCode::Char(c) if ctrl => {
            let lc = c.to_ascii_lowercase();
            match lc {
                'a'..='z' => vec![lc as u8 - b'a' + 1],
                '@' | ' ' | '2' => vec![0],
                '[' | '3' => vec![0x1b],
                '\\' | '4' => vec![0x1c],
                ']' | '5' => vec![0x1d],
                '^' | '6' => vec![0x1e],
                '_' | '-' | '7' => vec![0x1f],
                '?' | '8' => vec![0x7f],
                _ => c.to_string().into_bytes(),
            }
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => enter.bytes().to_vec(),
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => match bs {
            BackspaceMode::Del => vec![0x7f],
            BackspaceMode::Bs => vec![0x08],
        },
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => b"\x1b[A".to_vec(),
        KeyCode::Down => b"\x1b[B".to_vec(),
        KeyCode::Right => b"\x1b[C".to_vec(),
        KeyCode::Left => b"\x1b[D".to_vec(),
        KeyCode::Home => b"\x1b[H".to_vec(),
        KeyCode::End => b"\x1b[F".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::Insert => b"\x1b[2~".to_vec(),
        KeyCode::F(n) => match n {
            1 => b"\x1bOP".to_vec(),
            2 => b"\x1bOQ".to_vec(),
            3 => b"\x1bOR".to_vec(),
            4 => b"\x1bOS".to_vec(),
            5 => b"\x1b[15~".to_vec(),
            6 => b"\x1b[17~".to_vec(),
            7 => b"\x1b[18~".to_vec(),
            8 => b"\x1b[19~".to_vec(),
            9 => b"\x1b[20~".to_vec(),
            10 => b"\x1b[21~".to_vec(),
            11 => b"\x1b[23~".to_vec(),
            12 => b"\x1b[24~".to_vec(),
            _ => vec![],
        },
        _ => vec![],
    };
    if alt && !v.is_empty() {
        v.insert(0, 0x1b);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix() {
        assert_eq!(parse_prefix("ctrl-t").unwrap(), 't');
        assert_eq!(parse_prefix("Ctrl+A").unwrap(), 'a');
        assert!(parse_prefix("t").is_err());
    }

    #[test]
    fn bytes() {
        let k = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(key_bytes(&k, EnterMode::Cr, BackspaceMode::Del), vec![3]);
        let k = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(key_bytes(&k, EnterMode::Crlf, BackspaceMode::Del), b"\r\n".to_vec());
    }
}

/// Key of a user shortcut.
#[derive(Debug, Clone, PartialEq)]
pub enum BindKey {
    /// A key pressed directly (F5, alt-r, ctrl-g)
    Direct(KeyCode, KeyModifiers),
    /// Prefix (Ctrl-T) then this character
    Prefix(char),
}

/// "F5", "alt-r", "ctrl-g", "shift-F2", "prefix 1"
pub fn parse_binding_key(s: &str) -> Result<BindKey> {
    let l = s.trim().to_ascii_lowercase();
    if let Some(rest) = l.strip_prefix("prefix") {
        let r = rest.trim_start_matches([' ', '-', '+']);
        let mut ch = r.chars();
        return match (ch.next(), ch.next()) {
            (Some(c), None) => Ok(BindKey::Prefix(c)),
            _ => bail!("expected like \"prefix 1\""),
        };
    }
    let mut mods = KeyModifiers::NONE;
    let mut rest = l.as_str();
    loop {
        if let Some(r) = rest.strip_prefix("ctrl-").or_else(|| rest.strip_prefix("ctrl+")) {
            mods |= KeyModifiers::CONTROL;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("alt-").or_else(|| rest.strip_prefix("alt+")) {
            mods |= KeyModifiers::ALT;
            rest = r;
        } else if let Some(r) = rest.strip_prefix("shift-").or_else(|| rest.strip_prefix("shift+")) {
            mods |= KeyModifiers::SHIFT;
            rest = r;
        } else {
            break;
        }
    }
    let code = if let Some(n) = rest.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        if !(1..=12).contains(&n) {
            bail!("function keys are F1..F12");
        }
        KeyCode::F(n)
    } else {
        let mut ch = rest.chars();
        match (ch.next(), ch.next()) {
            (Some(c), None) => {
                if mods.is_empty() {
                    bail!("a plain letter would block typing; use alt-{c}, ctrl-{c} or \"prefix {c}\"");
                }
                KeyCode::Char(c)
            }
            _ => bail!("unknown key {s:?} (use F1..F12, alt-x, ctrl-x, prefix x)"),
        }
    };
    Ok(BindKey::Direct(code, mods))
}

/// Does a key event match a direct shortcut?
pub fn matches(b: &BindKey, k: &KeyEvent) -> bool {
    match b {
        BindKey::Direct(code, mods) => {
            let kc = match k.code {
                KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
                c => c,
            };
            let mut km = k.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
            if matches!(k.code, KeyCode::Char(_)) {
                km.remove(KeyModifiers::SHIFT);
            }
            kc == *code && km == *mods
        }
        BindKey::Prefix(_) => false,
    }
}

/// "reboot\r" with escapes \r \n \t \e \xNN \\ -> bytes
pub fn unescape(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            let mut b = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            continue;
        }
        match it.next() {
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('e') => out.push(0x1b),
            Some('0') => out.push(0),
            Some('x') => {
                let h: String = it.by_ref().take(2).collect();
                match u8::from_str_radix(&h, 16) {
                    Ok(b) => out.push(b),
                    Err(_) => out.extend_from_slice(format!("\\x{h}").as_bytes()),
                }
            }
            Some(o) => {
                let mut b = [0u8; 4];
                out.extend_from_slice(o.encode_utf8(&mut b).as_bytes());
            }
            None => out.push(b'\\'),
        }
    }
    out
}

#[cfg(test)]
mod bind_tests {
    use super::*;

    #[test]
    fn parse_and_match() {
        assert_eq!(parse_binding_key("F5").unwrap(), BindKey::Direct(KeyCode::F(5), KeyModifiers::NONE));
        assert_eq!(parse_binding_key("prefix 1").unwrap(), BindKey::Prefix('1'));
        let b = parse_binding_key("alt-r").unwrap();
        assert!(matches(&b, &KeyEvent::new(KeyCode::Char('r'), KeyModifiers::ALT)));
        assert!(!matches(&b, &KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)));
        assert!(parse_binding_key("r").is_err());
        assert_eq!(unescape("ab\\r\\x41\\\\"), b"ab\rA\\".to_vec());
    }
}
