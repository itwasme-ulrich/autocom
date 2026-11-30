//! Terminal plumbing shared by background sessions and panes: turning key and mouse events
//! back into the bytes a terminal would send, and following the input modes a program asks for.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

/// Input modes the program inside asked for (from its output).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Modes {
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    /// 0 = off, 1000 = clicks, 1002 = drag, 1003 = all motion
    pub mouse: u16,
    pub mouse_sgr: bool,
}

/// Follows "ESC [ ? n h/l" in a byte stream (sequences may be split across reads).
#[derive(Default)]
pub struct ModeTracker {
    pub modes: Modes,
    tail: Vec<u8>,
}

impl ModeTracker {
    pub fn feed(&mut self, data: &[u8]) {
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(data);
        let mut i = 0;
        while i + 2 < buf.len() {
            if buf[i] == 0x1b && buf[i + 1] == b'[' && buf[i + 2] == b'?' {
                let mut j = i + 3;
                while j < buf.len() && (buf[j].is_ascii_digit() || buf[j] == b';') {
                    j += 1;
                }
                if j >= buf.len() {
                    break; // incomplete, keep for the next read
                }
                let on = buf[j] == b'h';
                if on || buf[j] == b'l' {
                    for n in std::str::from_utf8(&buf[i + 3..j]).unwrap_or("").split(';').filter_map(|x| x.parse::<u16>().ok()) {
                        self.set(n, on);
                    }
                }
                i = j;
            }
            i += 1;
        }
        let keep = buf.len().saturating_sub(i).min(24);
        self.tail = buf[buf.len() - keep..].to_vec();
    }

    fn set(&mut self, n: u16, on: bool) {
        let m = &mut self.modes;
        match n {
            1 => m.app_cursor = on,
            2004 => m.bracketed_paste = on,
            1000 | 1002 | 1003 => {
                if on {
                    m.mouse = m.mouse.max(n);
                } else {
                    m.mouse = 0;
                }
            }
            1006 => m.mouse_sgr = on,
            1049 | 47 | 1047 if !on => {}
            _ => {}
        }
    }
}

fn modifier_param(m: KeyModifiers) -> u8 {
    1 + if m.contains(KeyModifiers::SHIFT) { 1 } else { 0 } + if m.contains(KeyModifiers::ALT) { 2 } else { 0 } + if m.contains(KeyModifiers::CONTROL) { 4 } else { 0 }
}

/// The bytes a terminal sends for a key.
pub fn key_bytes(k: &KeyEvent, modes: &Modes) -> Vec<u8> {
    if k.kind == KeyEventKind::Release {
        return vec![];
    }
    let m = k.modifiers;
    let ctrl = m.contains(KeyModifiers::CONTROL);
    let alt = m.contains(KeyModifiers::ALT);
    let mp = modifier_param(m - KeyModifiers::NONE);
    let csi = |fin: char| -> Vec<u8> {
        if mp > 1 {
            format!("\x1b[1;{mp}{fin}").into_bytes()
        } else if modes.app_cursor {
            format!("\x1bO{fin}").into_bytes()
        } else {
            format!("\x1b[{fin}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if mp > 1 {
            format!("\x1b[{n};{mp}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let mut v = match k.code {
        KeyCode::Char(c) if ctrl => {
            let lc = c.to_ascii_lowercase();
            let b = match lc {
                'a'..='z' => lc as u8 - b'a' + 1,
                '@' | ' ' | '2' => 0,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '7' => 0x1f,
                '?' | '8' => 0x7f,
                _ => return c.to_string().into_bytes(),
            };
            vec![b]
        }
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => return csi('A'),
        KeyCode::Down => return csi('B'),
        KeyCode::Right => return csi('C'),
        KeyCode::Left => return csi('D'),
        KeyCode::Home => return csi('H'),
        KeyCode::End => return csi('F'),
        KeyCode::PageUp => return tilde(5),
        KeyCode::PageDown => return tilde(6),
        KeyCode::Delete => return tilde(3),
        KeyCode::Insert => return tilde(2),
        KeyCode::F(n @ 1..=4) => {
            let fin = b"PQRS"[n as usize - 1] as char;
            return if mp > 1 { format!("\x1b[1;{mp}{fin}").into_bytes() } else { format!("\x1bO{fin}").into_bytes() };
        }
        KeyCode::F(n @ 5..=12) => return tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 5]),
        _ => vec![],
    };
    if alt && !v.is_empty() {
        v.insert(0, 0x1b);
    }
    v
}

/// Bytes for a mouse event, if the program asked for mouse reports. `dx`, `dy` move the
/// position into the program's own screen (0-based).
pub fn mouse_bytes(e: &MouseEvent, modes: &Modes, col: u16, row: u16) -> Vec<u8> {
    if modes.mouse == 0 {
        return vec![];
    }
    let (mut b, release) = match e.kind {
        MouseEventKind::Down(btn) => (button(btn), false),
        MouseEventKind::Up(btn) => (button(btn), true),
        MouseEventKind::Drag(btn) => {
            if modes.mouse < 1002 {
                return vec![];
            }
            (button(btn) + 32, false)
        }
        MouseEventKind::Moved => {
            if modes.mouse < 1003 {
                return vec![];
            }
            (35, false)
        }
        MouseEventKind::ScrollUp => (64, false),
        MouseEventKind::ScrollDown => (65, false),
        MouseEventKind::ScrollLeft => (66, false),
        MouseEventKind::ScrollRight => (67, false),
    };
    if e.modifiers.contains(KeyModifiers::SHIFT) {
        b += 4;
    }
    if e.modifiers.contains(KeyModifiers::ALT) {
        b += 8;
    }
    if e.modifiers.contains(KeyModifiers::CONTROL) {
        b += 16;
    }
    if modes.mouse_sgr {
        format!("\x1b[<{b};{};{}{}", col + 1, row + 1, if release { 'm' } else { 'M' }).into_bytes()
    } else {
        let b = if release { 3 } else { b };
        let enc = |v: u16| (v.min(222) + 33) as u8;
        vec![0x1b, b'[', b'M', b.wrapping_add(32), enc(col), enc(row)]
    }
}

fn button(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

/// Bytes for pasted text.
pub fn paste_bytes(s: &str, modes: &Modes) -> Vec<u8> {
    if modes.bracketed_paste {
        format!("\x1b[200~{s}\x1b[201~").into_bytes()
    } else {
        s.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// Any terminal event as input bytes (resize and focus give nothing).
#[allow(dead_code)]
pub fn event_bytes(ev: &Event, modes: &Modes) -> Vec<u8> {
    match ev {
        Event::Key(k) => key_bytes(k, modes),
        Event::Paste(s) => paste_bytes(s, modes),
        Event::Mouse(m) => mouse_bytes(m, modes, m.column, m.row),
        _ => vec![],
    }
}

/// Reset what a program may have switched on, so the terminal is usable after it.
pub const RESET_MODES: &str = "\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?1l\x1b[?25h\x1b[0m";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_follow_output_split_across_reads() {
        let mut t = ModeTracker::default();
        t.feed(b"abc\x1b[?100");
        t.feed(b"0h\x1b[?1006;2004h");
        assert_eq!(t.modes, Modes { app_cursor: false, bracketed_paste: true, mouse: 1000, mouse_sgr: true });
        t.feed(b"\x1b[?1000l\x1b[?1h");
        assert_eq!(t.modes.mouse, 0);
        assert!(t.modes.app_cursor);
    }

    #[test]
    fn keys_encode_like_a_terminal() {
        let m = Modes::default();
        let k = |c, md| key_bytes(&KeyEvent::new(c, md), &m);
        assert_eq!(k(KeyCode::Char('t'), KeyModifiers::CONTROL), vec![0x14]);
        assert_eq!(k(KeyCode::PageUp, KeyModifiers::SHIFT), b"\x1b[5;2~".to_vec());
        assert_eq!(k(KeyCode::Up, KeyModifiers::SHIFT), b"\x1b[1;2A".to_vec());
        assert_eq!(k(KeyCode::Up, KeyModifiers::NONE), b"\x1b[A".to_vec());
        assert_eq!(k(KeyCode::Char('x'), KeyModifiers::ALT), b"\x1bx".to_vec());
        let e = MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 4, row: 2, modifiers: KeyModifiers::NONE };
        let mm = Modes { mouse: 1002, mouse_sgr: true, ..Default::default() };
        assert_eq!(mouse_bytes(&e, &mm, 4, 2), b"\x1b[<0;5;3M".to_vec());
    }
}
