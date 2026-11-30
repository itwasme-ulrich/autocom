//! Turns received bytes into display output. Pure logic: no terminal, no files.
//!
//! The renderer emits `Out` items. The raw terminal, the TUI scrollback and the text log
//! all consume the same items, so the screen and the log always match.

use crate::ansi::{self, DIM, RESET};
use crate::config::{ColorMode, CrMode, DisplayCfg, HexMode, Rule, TsMode};
use chrono::{DateTime, Local};
use regex::Regex;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// Text (may hold SGR colors) appended to the current line.
    Append(String),
    /// Control sequence only a real terminal can act on (cursor moves, erase, BS). Others ignore it.
    Passthrough(String),
    /// Remove the last visible character of the current line (BS from the device).
    Backspace,
    /// The current line starts over with this content (lone CR).
    Restart(String),
    /// New full content of the current line (recolor, hex row update).
    Replace(String),
    /// The current line is finished.
    EndLine,
    /// A whole line of our own (autobaud, silence, notices), on a line by itself.
    Info(String),
    /// Received bytes that belong to the current line (for the text | hex split view).
    Bytes(Vec<u8>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
enum Esc {
    None,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

pub struct Clock {
    pub start: Instant,
    pub start_wall: DateTime<Local>,
}

impl Clock {
    pub fn new() -> Clock {
        Clock { start: Instant::now(), start_wall: Local::now() }
    }
    pub fn wall(&self, t: Instant) -> DateTime<Local> {
        let d = t.saturating_duration_since(self.start);
        self.start_wall + chrono::Duration::from_std(d).unwrap_or_default()
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

struct CompiledRule {
    re: Regex,
    sgr: String,
    line: bool,
}

pub struct Renderer {
    pub cfg: DisplayCfg,
    pub clock: Clock,
    rules: Vec<CompiledRule>,
    // current line
    line_open: bool,
    prefix: String,
    plain: String,
    colored: String,
    pending: String,
    printed: bool,
    dirty: bool,
    device_sgr: bool,
    pending_cr: bool,
    skip_lf: bool,
    last_line_start: Option<Instant>,
    last_rx: Option<Instant>,
    last_byte: Instant,
    utf8: Vec<u8>,
    esc: Esc,
    esc_buf: Vec<u8>,
    // hex dump
    row: Vec<u8>,
    row_t: Instant,
    offset: u64,
    row_dirty: bool,
    /// Received bytes of the line being built
    line_raw: Vec<u8>,
    /// Timing view: when the line's first byte came, and bytes received for it
    line_first: Option<Instant>,
    line_count: usize,
}

impl Renderer {
    pub fn new(cfg: DisplayCfg) -> Renderer {
        let now = Instant::now();
        let mut r = Renderer {
            rules: Vec::new(),
            cfg,
            clock: Clock::new(),
            line_open: false,
            prefix: String::new(),
            plain: String::new(),
            colored: String::new(),
            pending: String::new(),
            printed: false,
            dirty: false,
            device_sgr: false,
            pending_cr: false,
            skip_lf: false,
            last_line_start: None,
            last_rx: None,
            last_byte: now,
            utf8: Vec::new(),
            esc: Esc::None,
            esc_buf: Vec::new(),
            row: Vec::new(),
            row_t: now,
            offset: 0,
            row_dirty: false,
            line_raw: Vec::new(),
            line_first: None,
            line_count: 0,
        };
        r.set_rules(r.cfg.rules.clone());
        r
    }

    pub fn set_rules(&mut self, rules: Vec<Rule>) {
        self.rules = rules
            .iter()
            .filter_map(|r| {
                let re = Regex::new(&r.pattern).ok()?;
                let sgr = ansi::parse_color_spec(&r.color).ok()?;
                Some(CompiledRule { re, sgr, line: r.line })
            })
            .collect();
        self.cfg.rules = rules;
    }

    fn colors(&self) -> bool {
        self.cfg.color != ColorMode::Off
    }

    /// Wrap `text` in an SGR code unless colors are off.
    fn sty(&self, sgr: &str, text: &str) -> String {
        if self.colors() {
            format!("{sgr}{text}{RESET}")
        } else {
            text.to_string()
        }
    }

    pub fn ts_text(&self, t: Instant) -> String {
        match self.cfg.timestamp {
            TsMode::Off => String::new(),
            TsMode::Time | TsMode::Datetime => {
                let fmt = if !self.cfg.timestamp_format.is_empty() {
                    self.cfg.timestamp_format.as_str()
                } else if self.cfg.timestamp == TsMode::Time {
                    "%H:%M:%S%.3f"
                } else {
                    "%Y-%m-%d %H:%M:%S%.3f"
                };
                let mut s = String::new();
                use std::fmt::Write;
                if write!(s, "{}", self.clock.wall(t).format(fmt)).is_err() {
                    s = self.clock.wall(t).format("%H:%M:%S%.3f").to_string();
                }
                s
            }
            TsMode::Relative => format!("{:10.3}", t.saturating_duration_since(self.clock.start).as_secs_f64()),
            TsMode::Delta => {
                let d = self.last_line_start.map(|p| t.saturating_duration_since(p)).unwrap_or_default();
                format!("+{:8.3}", d.as_secs_f64())
            }
        }
    }

    fn prefix_for(&self, t: Instant) -> String {
        let ts = self.ts_text(t);
        if ts.is_empty() {
            String::new()
        } else {
            format!("{} ", self.sty(&crate::theme::get().timestamp, &format!("[{ts}]")))
        }
    }

    fn open_line(&mut self, t: Instant) {
        if self.line_open {
            return;
        }
        self.prefix = self.prefix_for(t);
        self.last_line_start = Some(t);
        self.line_first = Some(t);
        self.line_count = 0;
        self.line_open = true;
        self.plain.clear();
        self.colored.clear();
        self.pending = self.prefix.clone();
        self.printed = false;
        self.dirty = false;
        self.device_sgr = false;
    }

    fn push_text(&mut self, t: Instant, visible: &str, styled: Option<&str>) {
        self.open_line(t);
        self.plain.push_str(visible);
        let s = styled.unwrap_or(visible);
        self.colored.push_str(s);
        self.pending.push_str(s);
    }

    fn token(&mut self, t: Instant, tok: &str) {
        let styled = self.sty(DIM, tok);
        self.push_text(t, tok, Some(&styled));
    }

    fn flush(&mut self, out: &mut Vec<Out>) {
        if !self.pending.is_empty() {
            out.push(Out::Append(std::mem::take(&mut self.pending)));
            self.printed = true;
        }
    }

    fn apply_rules(&self) -> Option<String> {
        if !self.cfg.color.rules() || self.device_sgr || self.rules.is_empty() || self.plain.is_empty() {
            return None;
        }
        // (start, end, sgr); earlier rules win on overlap.
        let mut spans: Vec<(usize, usize, &str)> = Vec::new();
        for r in &self.rules {
            for m in r.re.find_iter(&self.plain) {
                if m.start() == m.end() {
                    continue;
                }
                let (s, e) = if r.line { (0, self.plain.len()) } else { (m.start(), m.end()) };
                if spans.iter().all(|(a, b, _)| e <= *a || s >= *b) {
                    spans.push((s, e, &r.sgr));
                }
                if r.line {
                    break;
                }
            }
        }
        if spans.is_empty() {
            return None;
        }
        spans.sort_by_key(|x| x.0);
        let mut s = String::with_capacity(self.plain.len() + spans.len() * 12);
        let mut pos = 0;
        for (a, b, sgr) in spans {
            s.push_str(&self.plain[pos..a]);
            s.push_str(sgr);
            s.push_str(&self.plain[a..b]);
            s.push_str(RESET);
            pos = b;
        }
        s.push_str(&self.plain[pos..]);
        Some(s)
    }

    fn end_line(&mut self, t: Instant, out: &mut Vec<Out>) {
        self.open_line(t);
        let recolored = self.apply_rules();
        let mut body = recolored.clone().unwrap_or_else(|| self.colored.clone());
        if self.device_sgr && self.colors() {
            body.push_str(RESET);
        }
        let suffix = self.timing_suffix(t);
        let full = format!("{}{}{suffix}", self.prefix, body);
        if !self.printed {
            out.push(Out::Append(full));
        } else if recolored.is_some() && !self.dirty {
            self.pending.clear();
            out.push(Out::Replace(full));
        } else {
            if self.device_sgr && self.colors() {
                self.pending.push_str(RESET);
            }
            self.pending.push_str(&suffix);
            self.flush(out);
        }
        out.push(Out::EndLine);
        self.line_open = false;
        self.pending.clear();
        self.plain.clear();
        self.colored.clear();
    }

    /// Timing view: "  <42 B, 3.10 ms>" after a finished line (length on the wire, first to last byte).
    fn timing_suffix(&mut self, t: Instant) -> String {
        let first = self.line_first.take();
        let n = std::mem::take(&mut self.line_count);
        if !self.cfg.timing || n == 0 {
            return String::new();
        }
        let span = first.map(|f| t.saturating_duration_since(f)).unwrap_or_default();
        let txt = if span >= Duration::from_micros(50) { format!("  <{n} B, {}>", fmt_ms(span)) } else { format!("  <{n} B>") };
        self.sty(&crate::theme::get().timestamp, &txt)
    }

    /// Close the current line without a line ending from the device (before an Info line).
    fn break_line(&mut self, out: &mut Vec<Out>) {
        if self.cfg.hex == HexMode::Dump && !self.row.is_empty() {
            self.finish_row(out);
        }
        if self.line_open {
            let suffix = self.timing_suffix(self.last_byte);
            self.pending.push_str(&suffix);
            self.flush(out);
            if self.device_sgr && self.colors() {
                out.push(Out::Append(RESET.to_string()));
            }
            out.push(Out::EndLine);
            self.line_open = false;
            self.pending.clear();
            self.plain.clear();
            self.colored.clear();
        }
    }

    fn carriage_return(&mut self, out: &mut Vec<Out>) {
        if !self.line_open {
            return;
        }
        self.pending.clear();
        self.plain.clear();
        self.colored.clear();
        self.device_sgr = false;
        out.push(Out::Restart(self.prefix.clone()));
        self.printed = true;
    }

    /// One of our own lines, with a timestamp, on a line by itself.
    pub fn info(&mut self, t: Instant, text: &str, sgr: &str, out: &mut Vec<Out>) {
        self.break_line(out);
        let p = self.prefix_for(t);
        out.push(Out::Info(format!("{p}{}", self.sty(sgr, text))));
    }

    pub fn at_line_start(&self) -> bool {
        !self.line_open && self.row.is_empty()
    }

    /// Bytes from the port (or local echo when `local` is true: no silence tracking).
    pub fn feed(&mut self, t: Instant, data: &[u8], local: bool, out: &mut Vec<Out>) {
        if !local {
            if let Some(last) = self.last_rx {
                let gap = t.saturating_duration_since(last);
                if self.cfg.silence && gap.as_secs_f64() >= self.cfg.silence_threshold && (self.at_line_start() || self.cfg.silence_midline) {
                    let txt = format!("---- silence {} ----", fmt_secs(gap));
                    let st = crate::theme::get().silence;
                    self.info(t, &txt, &st, out);
                }
            }
            // Timing view: a pause in the middle of a line is shown where it happened.
            if self.cfg.timing && self.line_open && self.cfg.hex != HexMode::Dump {
                if let Some(last) = self.last_rx {
                    let gap = t.saturating_duration_since(last);
                    if gap.as_secs_f64() * 1000.0 >= self.cfg.timing_gap_ms.max(0.01) {
                        let tok = format!("<+{}>", fmt_ms(gap));
                        let styled = self.sty(&crate::theme::get().silence, &tok);
                        self.push_text(t, &tok, Some(&styled));
                        self.dirty = true;
                    }
                }
            }
            self.last_rx = Some(t);
        }
        let dump = self.cfg.hex == HexMode::Dump;
        for &b in data {
            let before = out.len();
            let was_open = self.line_open;
            if !local {
                self.line_raw.push(b);
                if was_open {
                    self.line_count += 1;
                }
            }
            if dump {
                self.hex_byte(t, b, out);
            } else {
                self.text_byte(t, b, out);
            }
            if !local && !was_open && self.line_open {
                self.line_count += 1;
            }
            // Give the finished line its bytes, just before its end.
            if !local {
                if let Some(pos) = out[before..].iter().position(|o| *o == Out::EndLine) {
                    // A byte that starts the next line (after a lone CR) belongs to that line.
                    let carry = if !dump && b != b'\n' && b != b'\r' { self.line_raw.pop() } else { None };
                    let bytes = std::mem::take(&mut self.line_raw);
                    out.insert(before + pos, Out::Bytes(bytes));
                    if let Some(c) = carry {
                        self.line_raw.push(c);
                    }
                }
            }
        }
        if !self.line_raw.is_empty() {
            out.push(Out::Bytes(std::mem::take(&mut self.line_raw)));
        }
        self.last_byte = t;
        if self.cfg.flush_ms == 0 {
            self.flush_partial(out);
        }
    }

    fn flush_partial(&mut self, out: &mut Vec<Out>) {
        if self.cfg.hex == HexMode::Dump {
            if !self.row.is_empty() {
                let s = self.row_text();
                out.push(if self.printed { Out::Replace(s) } else { Out::Append(s) });
                self.printed = true;
                self.row_dirty = false;
            }
        } else {
            self.flush(out);
        }
    }

    /// Call every few ms: prints unfinished lines after `flush_ms` idle.
    pub fn tick(&mut self, now: Instant, out: &mut Vec<Out>) {
        let idle = now.saturating_duration_since(self.last_byte);
        if idle >= Duration::from_millis(self.cfg.flush_ms) {
            if self.cfg.hex == HexMode::Dump {
                if !self.row.is_empty() && (!self.printed || self.row_dirty) {
                    self.flush_partial(out);
                }
            } else {
                self.flush(out);
            }
        }
    }

    pub fn needs_tick(&self) -> bool {
        !self.pending.is_empty() || (self.cfg.hex == HexMode::Dump && !self.row.is_empty() && (!self.printed || self.row_dirty))
    }

    fn text_byte(&mut self, t: Instant, b: u8, out: &mut Vec<Out>) {
        let escaped = self.cfg.hex == HexMode::Escaped;
        // Escape sequences from the device.
        if self.esc != Esc::None {
            self.esc_buf.push(b);
            let done = match self.esc {
                Esc::Esc => match b {
                    b'[' => {
                        self.esc = Esc::Csi;
                        false
                    }
                    b']' => {
                        self.esc = Esc::Osc;
                        false
                    }
                    _ => true,
                },
                Esc::Csi => (0x40..=0x7e).contains(&b),
                Esc::Osc => {
                    if b == 0x1b {
                        self.esc = Esc::OscEsc;
                    }
                    b == 0x07
                }
                Esc::OscEsc => true,
                Esc::None => true,
            };
            if done || self.esc_buf.len() > 64 {
                let kind = self.esc;
                self.esc = Esc::None;
                let seq = String::from_utf8_lossy(&self.esc_buf).into_owned();
                self.esc_buf.clear();
                self.escape_done(t, kind, &seq, out);
            }
            return;
        }
        if self.pending_cr {
            self.pending_cr = false;
            if b == b'\n' {
                if escaped {
                    self.token(t, "\\n");
                }
                self.end_line(t, out);
                return;
            }
            self.carriage_return(out);
        }
        if b != b'\n' && b != b'\r' {
            self.skip_lf = false;
        }
        // Finish a pending UTF-8 sequence.
        if !self.utf8.is_empty() {
            if (0x80..0xc0).contains(&b) {
                self.utf8.push(b);
                let need = utf8_len(self.utf8[0]);
                if self.utf8.len() == need {
                    let bytes = std::mem::take(&mut self.utf8);
                    match std::str::from_utf8(&bytes) {
                        Ok(s) => {
                            let s = s.to_string();
                            self.push_text(t, &s, None);
                        }
                        Err(_) => {
                            for x in bytes {
                                self.token(t, &format!("\\x{x:02x}"));
                            }
                        }
                    }
                }
                return;
            }
            let bytes = std::mem::take(&mut self.utf8);
            for x in bytes {
                self.token(t, &format!("\\x{x:02x}"));
            }
        }
        match b {
            b'\r' => {
                if escaped {
                    self.token(t, "\\r");
                }
                match self.cfg.rx_cr {
                    CrMode::Return => self.pending_cr = true,
                    CrMode::Newline => {
                        self.end_line(t, out);
                        self.skip_lf = true;
                    }
                    CrMode::Ignore => {}
                }
            }
            b'\n' => {
                if self.skip_lf {
                    self.skip_lf = false;
                    return;
                }
                if escaped {
                    self.token(t, "\\n");
                }
                self.end_line(t, out);
            }
            0x1b if !escaped => {
                self.esc = Esc::Esc;
                self.esc_buf.clear();
                self.esc_buf.push(b);
            }
            0x08 if !escaped => {
                self.open_line(t);
                if self.plain.pop().is_some() {
                    pop_visible(&mut self.colored);
                }
                self.flush(out);
                out.push(Out::Passthrough("\x08".into()));
                out.push(Out::Backspace);
                self.dirty = true;
            }
            0x07 if !escaped => {
                self.flush(out);
                out.push(Out::Passthrough("\x07".into()));
            }
            b'\t' if !escaped => self.push_text(t, "\t", None),
            0x00..=0x1f | 0x7f => self.token(t, &format!("\\x{b:02x}")),
            0x20..=0x7e => {
                let c = b as char;
                let mut tmp = [0u8; 4];
                let s = c.encode_utf8(&mut tmp);
                self.push_text(t, s, None);
            }
            _ => {
                if utf8_len(b) > 1 {
                    self.utf8.push(b);
                } else {
                    self.token(t, &format!("\\x{b:02x}"));
                }
            }
        }
    }

    fn escape_done(&mut self, t: Instant, kind: Esc, seq: &str, out: &mut Vec<Out>) {
        match kind {
            Esc::Csi if seq.ends_with('m') => {
                if self.cfg.color.device() {
                    self.open_line(t);
                    self.colored.push_str(seq);
                    self.pending.push_str(seq);
                    self.device_sgr = true;
                }
            }
            Esc::Csi | Esc::Esc => {
                // Cursor moves, erase line, etc: let a real terminal handle them (shell line editing).
                self.flush(out);
                out.push(Out::Passthrough(seq.to_string()));
                if self.line_open {
                    self.dirty = true;
                }
            }
            _ => {} // OSC (window title...) dropped
        }
    }

    // ---- hex dump ----

    fn row_text(&self) -> String {
        let mut hex = String::with_capacity(16 * 3 + 2);
        let mut asc = String::with_capacity(16);
        for (i, &b) in self.row.iter().enumerate() {
            if i == 8 {
                hex.push(' ');
            }
            let h = format!("{b:02x} ");
            let (hs, a) = match b {
                0x20..=0x7e => (h, (b as char).to_string()),
                b'\r' | b'\n' => (self.sty("\x1b[36m", &h), self.sty("\x1b[36m", "·")),
                _ => (self.sty(DIM, &h), self.sty(DIM, ".")),
            };
            hex.push_str(&hs);
            asc.push_str(&a);
        }
        let n = self.row.len();
        let pad = (16 - n) * 3 + if n <= 8 { 1 } else { 0 };
        let p = self.prefix_for(self.row_t);
        format!("{p}{} {}{} {}{}{}", self.sty(DIM, &format!("{:06x}", self.offset)), hex, " ".repeat(pad), self.sty(DIM, "|"), asc, self.sty(DIM, "|"))
    }

    fn finish_row(&mut self, out: &mut Vec<Out>) {
        let s = self.row_text();
        out.push(if self.printed { Out::Replace(s) } else { Out::Append(s) });
        out.push(Out::EndLine);
        self.offset += self.row.len() as u64;
        self.row.clear();
        self.printed = false;
        self.row_dirty = false;
    }

    fn hex_byte(&mut self, t: Instant, b: u8, out: &mut Vec<Out>) {
        if !self.row.is_empty() && t.saturating_duration_since(self.last_byte) > Duration::from_millis(100) {
            self.finish_row(out);
        }
        if self.row.is_empty() {
            self.row_t = t;
            self.last_line_start = Some(t);
            self.printed = false;
        } else if self.printed {
            // Row already shown partly: refresh it on the next tick.
            self.row_dirty = true;
        }
        self.row.push(b);
        self.last_byte = t;
        if self.row.len() == 16 {
            self.finish_row(out);
        }
    }

    /// Finish whatever is open (before a mode change or exit).
    pub fn finish(&mut self, out: &mut Vec<Out>) {
        if self.cfg.hex == HexMode::Dump {
            if !self.row.is_empty() {
                self.finish_row(out);
            }
        } else {
            self.break_line(out);
        }
    }

    pub fn set_hex(&mut self, mode: HexMode, out: &mut Vec<Out>) {
        self.finish(out);
        self.cfg.hex = mode;
        self.utf8.clear();
        self.esc = Esc::None;
    }
}

/// "0.42 ms", "3.10 ms", "125 ms", "2.50 s"
pub fn fmt_ms(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 10.0 {
        format!("{ms:.2} ms")
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.2} s", ms / 1000.0)
    }
}

pub fn fmt_secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 60.0 {
        format!("{s:.3} s")
    } else if s < 3600.0 {
        format!("{}m{:06.3}s", (s / 60.0) as u64, s % 60.0)
    } else {
        format!("{}h{:02}m{:02}s", (s / 3600.0) as u64, ((s % 3600.0) / 60.0) as u64, (s % 60.0) as u64)
    }
}

fn utf8_len(lead: u8) -> usize {
    match lead {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    }
}

/// Remove the last visible char from a string with escapes.
fn pop_visible(s: &mut String) {
    // Find byte index of the last char that is not part of an escape sequence.
    let mut last_vis: Option<usize> = None;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c == '\x1b' {
            if let Some(&(_, '[')) = it.peek() {
                it.next();
                for (_, c) in it.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            continue;
        }
        last_vis = Some(i);
    }
    if let Some(i) = last_vis {
        s.remove(i);
    }
}

/// Lines for the TUI scrollback and the text log, built from `Out` items.
/// A line read back from the history file: (index, text, plain, bytes)
type CachedLine = (usize, String, String, Vec<u8>);

pub struct Screen {
    lines: VecDeque<String>,
    /// The same lines without colors (for search and filters).
    plain: VecDeque<String>,
    /// Received bytes of each line (empty for autocom's own lines).
    bytes: VecDeque<Vec<u8>>,
    pub cur_bytes: Vec<u8>,
    pub cur: String,
    pub max: usize,
    /// Bumped on every change, so the TUI knows when to redraw.
    pub version: u64,
    /// Total lines ever pushed (for scroll anchoring).
    pub pushed: u64,
    /// Older lines kept on disk (when enabled)
    history: RefCell<Option<crate::history::History>>,
    /// The last line read back from the history file: (index, text, plain, bytes)
    cache: RefCell<Option<CachedLine>>,
}

impl Screen {
    pub fn new(max: usize) -> Screen {
        Screen {
            lines: VecDeque::new(),
            plain: VecDeque::new(),
            bytes: VecDeque::new(),
            cur_bytes: Vec::new(),
            cur: String::new(),
            max: max.max(100),
            version: 0,
            pushed: 0,
            history: RefCell::new(None),
            cache: RefCell::new(None),
        }
    }

    /// Keep lines that leave memory in a history file (or stop, dropping that file).
    pub fn set_disk_history(&mut self, on: bool) -> Result<(), String> {
        let h = self.history.get_mut();
        if on && h.is_none() {
            *h = Some(crate::history::History::new().map_err(|e| e.to_string())?);
        } else if !on {
            *h = None;
            *self.cache.get_mut() = None;
        }
        Ok(())
    }

    pub fn disk_history(&self) -> Option<(usize, u64)> {
        self.history.borrow().as_ref().map(|h| (h.len(), h.size()))
    }

    fn push(&mut self, line: String, bytes: Vec<u8>, done: &mut Vec<String>) {
        done.push(line.clone());
        self.bytes.push_back(bytes);
        self.plain.push_back(ansi::strip(&line));
        self.lines.push_back(line);
        self.pushed += 1;
        while self.lines.len() > self.max {
            let l = self.lines.pop_front().unwrap_or_default();
            self.plain.pop_front();
            let b = self.bytes.pop_front().unwrap_or_default();
            if let Some(h) = self.history.get_mut() {
                h.push(&l, &b);
            }
        }
    }

    /// Apply one item. Finished lines are added to `done` (for the log).
    pub fn apply(&mut self, o: &Out, done: &mut Vec<String>) {
        self.version += 1;
        match o {
            Out::Append(s) => self.cur.push_str(s),
            Out::Passthrough(_) => {}
            Out::Backspace => pop_visible(&mut self.cur),
            Out::Restart(s) | Out::Replace(s) => self.cur = s.clone(),
            Out::EndLine => {
                let l = std::mem::take(&mut self.cur);
                let b = std::mem::take(&mut self.cur_bytes);
                self.push(l, b, done);
            }
            Out::Info(s) => {
                if !self.cur.is_empty() {
                    let l = std::mem::take(&mut self.cur);
                    let b = std::mem::take(&mut self.cur_bytes);
                    self.push(l, b, done);
                }
                self.push(s.clone(), Vec::new(), done);
            }
            Out::Bytes(b) => self.cur_bytes.extend_from_slice(b),
        }
    }

    /// Lines kept (history file and memory), not counting the unfinished line.
    pub fn len(&self) -> usize {
        self.disk_len() + self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn disk_len(&self) -> usize {
        self.history.borrow().as_ref().map(|h| h.len()).unwrap_or(0)
    }

    /// Lines in memory.
    pub fn mem_len(&self) -> usize {
        self.lines.len()
    }

    /// Absolute number (counted since start) of the oldest kept line; the unfinished line is `pushed`.
    pub fn first_abs(&self) -> u64 {
        self.pushed - self.len() as u64
    }

    fn read_disk(&self, i: usize) -> (String, String, Vec<u8>) {
        if let Some((ci, l, p, b)) = self.cache.borrow().as_ref() {
            if *ci == i {
                return (l.clone(), p.clone(), b.clone());
            }
        }
        let (l, b): (String, Vec<u8>) = self.history.borrow_mut().as_mut().and_then(|h| h.get(i)).unwrap_or_default();
        let p = ansi::strip(&l);
        *self.cache.borrow_mut() = Some((i, l.clone(), p.clone(), b.clone()));
        (l, p, b)
    }

    /// Line `i` (0 = oldest kept) with colors.
    pub fn line_at(&self, i: usize) -> Cow<'_, str> {
        let d = self.disk_len();
        if i >= d {
            return self.lines.get(i - d).map(|s| Cow::Borrowed(s.as_str())).unwrap_or_default();
        }
        Cow::Owned(self.read_disk(i).0)
    }

    /// Line `i` without colors.
    pub fn plain_at(&self, i: usize) -> Cow<'_, str> {
        let d = self.disk_len();
        if i >= d {
            return self.plain.get(i - d).map(|s| Cow::Borrowed(s.as_str())).unwrap_or_default();
        }
        Cow::Owned(self.read_disk(i).1)
    }

    /// Received bytes of line `i`.
    pub fn bytes_at(&self, i: usize) -> Cow<'_, [u8]> {
        let d = self.disk_len();
        if i >= d {
            return self.bytes.get(i - d).map(|b| Cow::Borrowed(&b[..])).unwrap_or_default();
        }
        Cow::Owned(self.read_disk(i).2)
    }

    /// Line by absolute number, without colors ("" if no longer kept).
    pub fn plain_abs(&self, abs: u64) -> Cow<'_, str> {
        let first = self.first_abs();
        if abs < first || abs >= self.pushed {
            return Cow::Borrowed("");
        }
        self.plain_at((abs - first) as usize)
    }

    pub fn clear(&mut self) {
        self.plain.clear();
        self.bytes.clear();
        self.cur_bytes.clear();
        self.lines.clear();
        self.cur.clear();
        if let Some(h) = self.history.get_mut() {
            h.clear();
        }
        *self.cache.get_mut() = None;
        // Everything before now is gone: keep line numbers counting on.
        self.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(f: impl FnOnce(&mut DisplayCfg)) -> Renderer {
        let mut c = DisplayCfg { timestamp: TsMode::Off, flush_ms: 0, rules: vec![], ..Default::default() };
        f(&mut c);
        Renderer::new(c)
    }

    fn run(r: &mut Renderer, chunks: &[&[u8]]) -> (Vec<String>, String) {
        let mut s = Screen::new(1000);
        let mut done = Vec::new();
        let t = Instant::now();
        for c in chunks {
            let mut out = Vec::new();
            r.feed(t, c, false, &mut out);
            for o in &out {
                s.apply(o, &mut done);
            }
        }
        (s.lines.iter().map(|l| ansi::strip(l)).collect(), ansi::strip(&s.cur))
    }

    #[test]
    fn prompt_shows_without_newline() {
        let mut x = r(|_| {});
        let (lines, cur) = run(&mut x, &[b"boot ok\r\n", b" $  "]);
        assert_eq!(lines, vec!["boot ok"]);
        assert_eq!(cur, " $  ");
    }

    #[test]
    fn crlf_split_across_chunks() {
        let mut x = r(|_| {});
        let (lines, cur) = run(&mut x, &[b"abc\r", b"\ndef\r\n"]);
        assert_eq!(lines, vec!["abc", "def"]);
        assert_eq!(cur, "");
    }

    #[test]
    fn lone_cr_restarts_line() {
        let mut x = r(|_| {});
        let (lines, cur) = run(&mut x, &[b"10%\r20%\r30%"]);
        assert!(lines.is_empty());
        assert_eq!(cur, "30%");
    }

    #[test]
    fn backspace_and_utf8() {
        let mut x = r(|_| {});
        let (_, cur) = run(&mut x, &["état ab".as_bytes(), b"\x08 \x08"]);
        assert_eq!(cur, "état a");
    }

    #[test]
    fn rules_color_whole_line_once_finished() {
        let mut x = r(|c| c.rules = vec![Rule { pattern: "ERROR".into(), color: "red".into(), line: false }]);
        let mut out = Vec::new();
        x.feed(Instant::now(), b"an ERROR here\n", false, &mut out);
        assert_eq!(out[0], Out::Append("an \x1b[31mERROR\x1b[0m here".into()));
    }

    #[test]
    fn device_color_kept_or_dropped() {
        let mut x = r(|_| {});
        let (lines, _) = run(&mut x, &[b"\x1b[32mgreen\x1b[0m\n"]);
        assert_eq!(lines, vec!["green"]);
        let mut x = r(|c| c.color = ColorMode::Off);
        let mut out = Vec::new();
        x.feed(Instant::now(), b"\x1b[32mgreen\x1b[0m\n", false, &mut out);
        assert_eq!(out[0], Out::Append("green".into()));
    }

    #[test]
    fn hex_dump_rows() {
        let mut x = r(|c| c.hex = HexMode::Dump);
        let (lines, _) = run(&mut x, &[b"0123456789abcdefXY"]);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("30 31 32 33 34 35 36 37  38 39 61 62 63 64 65 66"), "{}", lines[0]);
        assert!(lines[0].ends_with("|0123456789abcdef|"));
    }

    #[test]
    fn silence_line() {
        let mut x = r(|c| {
            c.silence = true;
            c.silence_threshold = 1.0
        });
        let t = Instant::now();
        let mut s = Screen::new(100);
        let mut done = Vec::new();
        let mut out = Vec::new();
        x.feed(t, b"a\n", false, &mut out);
        x.feed(t + Duration::from_millis(3200), b"b\n", false, &mut out);
        for o in &out {
            s.apply(o, &mut done);
        }
        let v: Vec<String> = s.lines.iter().map(|l| ansi::strip(l)).collect();
        assert_eq!(v, vec!["a", "---- silence 3.200 s ----", "b"]);
    }

    #[test]
    fn line_bytes_follow_lines() {
        let mut x = r(|_| {});
        let mut s = Screen::new(100);
        let mut done = Vec::new();
        let t = Instant::now();
        for c in [&b"ab\r"[..], b"\ncd\n", b"x\ry"] {
            let mut out = Vec::new();
            x.feed(t, c, false, &mut out);
            for o in &out {
                s.apply(o, &mut done);
            }
        }
        assert_eq!(s.bytes, vec![b"ab\r\n".to_vec(), b"cd\n".to_vec()]);
        assert_eq!(s.cur_bytes, b"x\ry".to_vec());
    }

    #[test]
    fn timing_view_shows_length_and_pauses() {
        let mut r = r(|c| {
            c.timing = true;
            c.timing_gap_ms = 5.0;
        });
        let mut s = Screen::new(1000);
        let mut done = Vec::new();
        let t0 = Instant::now();
        for (dt, chunk) in [(0u64, &b"ab"[..]), (20, b"cd\r\n"), (21, b"x\r\n")] {
            let mut out = Vec::new();
            r.feed(t0 + Duration::from_millis(dt), chunk, false, &mut out);
            for o in &out {
                s.apply(o, &mut done);
            }
        }
        let lines: Vec<String> = s.lines.iter().map(|l| ansi::strip(l)).collect();
        assert_eq!(lines, vec!["ab<+20 ms>cd  <6 B, 20 ms>", "x  <3 B>"]);
    }

    #[test]
    fn escaped_mode_shows_line_endings() {
        let mut x = r(|c| c.hex = HexMode::Escaped);
        let (lines, _) = run(&mut x, &[b"ok\r\n"]);
        assert_eq!(lines, vec!["ok\\r\\n"]);
    }
}
