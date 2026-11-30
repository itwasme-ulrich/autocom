//! Raw terminal output: bytes go straight to stdout as they come.

use crate::ansi;
use crate::render::Out;
use std::io::Write;

pub struct RawOut {
    buf: Vec<u8>,
    at_start: bool,
    width: usize,
    pub cols: usize,
    /// Plain output for pipes: no cursor tricks.
    pub plain: bool,
}

impl RawOut {
    pub fn new(plain: bool) -> RawOut {
        let cols = crossterm::terminal::size().map(|(c, _)| c as usize).unwrap_or(80);
        RawOut { buf: Vec::with_capacity(16384), at_start: true, width: 0, cols, plain }
    }

    fn nl(&self) -> &'static [u8] {
        if self.plain {
            b"\n"
        } else {
            b"\r\n"
        }
    }

    fn text_width(s: &str) -> usize {
        ansi::strip(s).chars().map(|c| if c == '\t' { 8 } else { unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) }).sum()
    }

    pub fn apply(&mut self, o: &Out) {
        match o {
            Out::Append(s) => {
                self.buf.extend_from_slice(s.as_bytes());
                self.width += Self::text_width(s);
                if !s.is_empty() {
                    self.at_start = false;
                }
            }
            Out::Passthrough(s) => {
                if !self.plain {
                    self.buf.extend_from_slice(s.as_bytes());
                }
                if s == "\x08" {
                    self.width = self.width.saturating_sub(1);
                }
            }
            Out::Backspace | Out::Bytes(_) => {}
            Out::Restart(s) => {
                if self.plain {
                    self.buf.extend_from_slice(self.nl());
                } else {
                    self.buf.extend_from_slice(b"\r\x1b[2K");
                }
                self.buf.extend_from_slice(s.as_bytes());
                self.width = Self::text_width(s);
                self.at_start = s.is_empty();
            }
            Out::Replace(s) => {
                // Only redraw if the old content still sits on one terminal row.
                if !self.plain && self.width < self.cols {
                    self.buf.extend_from_slice(b"\r\x1b[2K");
                    self.buf.extend_from_slice(s.as_bytes());
                    self.width = Self::text_width(s);
                    self.at_start = false;
                }
            }
            Out::EndLine => {
                let nl = self.nl();
                self.buf.extend_from_slice(nl);
                self.at_start = true;
                self.width = 0;
            }
            Out::Info(s) => {
                if !self.at_start {
                    let nl = self.nl();
                    self.buf.extend_from_slice(nl);
                }
                self.buf.extend_from_slice(s.as_bytes());
                let nl = self.nl();
                self.buf.extend_from_slice(nl);
                self.at_start = true;
                self.width = 0;
            }
        }
    }

    /// Print whole lines, then an unfinished line (after a return from the full-screen view).
    pub fn print_lines(&mut self, lines: &[String], cur: &str) {
        for l in lines {
            self.buf.extend_from_slice(l.as_bytes());
            self.buf.extend_from_slice(b"\r\n");
        }
        self.buf.extend_from_slice(cur.as_bytes());
        self.at_start = cur.is_empty();
        self.width = Self::text_width(cur);
    }

    pub fn write_bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    pub fn flush(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&self.buf);
        let _ = out.flush();
        self.buf.clear();
    }
}
