//! Search bar over the whole scrollback, the list of all matches, and line filters.

use super::*;
use crate::search::{self, Hit, LineFilter, Query};

/// Stop collecting matches after this many (the count then shows "+").
const MAX_HITS: usize = 200_000;

#[derive(Default)]
pub(super) struct Find {
    pub input: InputLine,
    pub q: Query,
    pub re: Option<regex::Regex>,
    pub err: Option<String>,
    /// Matches in finished lines, oldest first.
    pub hits: Vec<Hit>,
    /// Finished lines below this absolute number have been searched.
    scanned_to: u64,
    pub cur: Option<usize>,
    pub capped: bool,
}

impl App {
    fn line_visible(&self, plain: &str) -> bool {
        !self.filter.active() || self.filter.pass(plain)
    }

    /// Open the search bar (from any mode; it uses the full-screen view).
    pub(super) fn find_open(&mut self) {
        self.find_open = true;
        self.overlay = None;
        let t = self.find.q.text.clone();
        self.find.input.set(&t);
        self.sync_screen_mode();
        self.find_recompute(true);
        self.tui_dirty = true;
    }

    pub(super) fn find_close(&mut self) {
        self.find_open = false;
        self.sync_screen_mode();
        self.tui_dirty = true;
    }

    /// Search everything again (query, switches or filter changed).
    pub(super) fn find_recompute(&mut self, jump: bool) {
        self.find.q.text = self.find.input.text();
        self.find.hits.clear();
        self.find.cur = None;
        self.find.capped = false;
        self.find.scanned_to = self.screen.first_abs();
        match search::compile(&self.find.q) {
            Ok(re) => {
                self.find.re = re;
                self.find.err = None;
            }
            Err(e) => {
                self.find.re = None;
                self.find.err = Some(e);
            }
        }
        self.find_scan_new();
        if jump && !self.find.hits.is_empty() {
            // Start from the newest match at or above the bottom of the view.
            let idx = if self.scroll == 0 {
                self.find.hits.len() - 1
            } else {
                let bottom = self.view_bottom_abs();
                self.find.hits.iter().rposition(|h| h.line <= bottom).unwrap_or(0)
            };
            self.find_select(idx);
        }
        self.tui_dirty = true;
    }

    /// Search lines that arrived since the last scan, and forget matches that left the scrollback.
    pub(super) fn find_scan_new(&mut self) {
        let first = self.screen.first_abs();
        let drop = self.find.hits.iter().take_while(|h| h.line < first).count();
        if drop > 0 {
            self.find.hits.drain(..drop);
            self.find.cur = self.find.cur.and_then(|c| c.checked_sub(drop));
        }
        let Some(re) = self.find.re.clone() else {
            self.find.scanned_to = self.screen.pushed;
            return;
        };
        let start = self.find.scanned_to.max(first);
        for abs in start..self.screen.pushed {
            if self.find.hits.len() >= MAX_HITS {
                self.find.capped = true;
                break;
            }
            let plain = self.screen.plain_abs(abs).into_owned();
            if !self.line_visible(&plain) {
                continue;
            }
            for (s, e) in search::find_in(&re, &plain) {
                self.find.hits.push(Hit { line: abs, start: s, end: e });
            }
        }
        self.find.scanned_to = self.screen.pushed;
    }

    /// Absolute number of the line at the bottom of the output pane.
    pub(super) fn view_bottom_abs(&self) -> u64 {
        let first = self.screen.first_abs();
        let mut skip = self.scroll;
        let mut i = self.screen.len();
        if !self.filter.active() {
            return if skip < i { first + (i - 1 - skip) as u64 } else { self.screen.pushed };
        }
        while i > 0 {
            i -= 1;
            if !self.line_visible(&self.screen.plain_at(i)) {
                continue;
            }
            if skip == 0 {
                return first + i as u64;
            }
            skip -= 1;
        }
        self.screen.pushed
    }

    /// Shown lines after `abs` (counting the unfinished line).
    pub(super) fn visible_after(&self, abs: u64) -> usize {
        let first = self.screen.first_abs();
        let mut n = 0;
        if !self.screen.cur.is_empty() && self.line_visible(&ansi::strip(&self.screen.cur)) {
            n += 1;
        }
        let from = (abs + 1).saturating_sub(first) as usize;
        let len = self.screen.len();
        if !self.filter.active() {
            return n + len.saturating_sub(from);
        }
        for i in from..len {
            if self.line_visible(&self.screen.plain_at(i)) {
                n += 1;
            }
        }
        n
    }

    /// Shown lines in the scrollback (for the scroll limit).
    pub(super) fn visible_total(&self) -> usize {
        let len = self.screen.len();
        if !self.filter.active() {
            return len;
        }
        // Lines in the history file are counted once per filter and kept.
        let disk = len - self.screen.mem_len();
        let (dl, gen, mut count) = self.disk_vis.get();
        if dl != disk || gen != self.filter_gen {
            let from = if gen == self.filter_gen && dl < disk { dl } else { count = 0; 0 };
            count += (from..disk).filter(|&i| self.filter.pass(&self.screen.plain_at(i))).count();
            self.disk_vis.set((disk, self.filter_gen, count));
        }
        count + (disk..len).filter(|&i| self.filter.pass(&self.screen.plain_at(i))).count()
    }

    /// Select a match and scroll so that it is on screen.
    pub(super) fn find_select(&mut self, idx: usize) {
        let Some(h) = self.find.hits.get(idx).copied() else { return };
        self.find.cur = Some(idx);
        let page = self.page();
        let after = self.visible_after(h.line);
        if after < self.scroll || after >= self.scroll + page.saturating_sub(1) {
            self.scroll = after.saturating_sub(page / 2);
        }
        self.last_pushed = self.screen.pushed;
        self.tui_dirty = true;
    }

    /// Next (newer, `dir` = 1) or previous (older, -1) match, wrapping around.
    pub(super) fn find_step(&mut self, dir: i64) {
        let n = self.find.hits.len();
        if n == 0 {
            return;
        }
        let idx = match self.find.cur {
            Some(c) => (c as i64 + dir).rem_euclid(n as i64) as usize,
            None if dir > 0 => 0,
            None => n - 1,
        };
        self.find_select(idx);
    }

    pub(super) fn find_bar_info(&self) -> (String, bool) {
        let flags = self.find.q.flags();
        let keys = if self.find.q.text.is_empty() { "Alt-C case  Alt-W word  Alt-R regex  Alt-X hex  Esc close" } else { "↑↓ prev/next  Alt-L list  Esc close" };
        if let Some(e) = &self.find.err {
            return (format!("{e}  [{flags}]"), true);
        }
        let count = if self.find.q.text.is_empty() {
            String::new()
        } else if self.find.hits.is_empty() {
            "No results".into()
        } else {
            let plus = if self.find.capped { "+" } else { "" };
            match self.find.cur {
                Some(c) => format!("{} of {}{plus}", c + 1, self.find.hits.len()),
                None => format!("{}{plus} matches", self.find.hits.len()),
            }
        };
        let fl = if flags.is_empty() { String::new() } else { format!("[{flags}] ") };
        (format!("{count}  {fl}{keys} "), false)
    }

    pub(super) fn find_key(&mut self, k: KeyEvent) {
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        self.tui_dirty = true;
        match k.code {
            KeyCode::Esc => self.find_close(),
            KeyCode::Char(c) if alt => {
                match c.to_ascii_lowercase() {
                    'c' => self.find.q.case = !self.find.q.case,
                    'w' => self.find.q.word = !self.find.q.word,
                    'r' => {
                        self.find.q.regex = !self.find.q.regex;
                        if self.find.q.regex {
                            self.find.q.hex = false;
                        }
                    }
                    'x' => {
                        self.find.q.hex = !self.find.q.hex;
                        if self.find.q.hex {
                            self.find.q.regex = false;
                        }
                    }
                    'l' => {
                        self.find_list_open();
                        return;
                    }
                    _ => return,
                }
                self.find_recompute(true);
            }
            KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
                'u' => {
                    self.find.input.set("");
                    self.find_recompute(true);
                }
                'w' => {
                    self.find.input.delete_word();
                    self.find_recompute(true);
                }
                'n' => self.find_step(1),
                'p' => self.find_step(-1),
                'l' => self.find_list_open(),
                'c' => self.find_close(),
                _ => {}
            },
            KeyCode::Char(c) => {
                self.find.input.insert(c);
                self.find_recompute(true);
            }
            KeyCode::Backspace => {
                self.find.input.backspace();
                self.find_recompute(true);
            }
            KeyCode::Delete => {
                self.find.input.delete();
                self.find_recompute(true);
            }
            KeyCode::Left => self.find.input.cursor = self.find.input.cursor.saturating_sub(1),
            KeyCode::Right => self.find.input.cursor = (self.find.input.cursor + 1).min(self.find.input.buf.len()),
            KeyCode::Home => self.find.input.cursor = 0,
            KeyCode::End => self.find.input.cursor = self.find.input.buf.len(),
            KeyCode::Enter if shift => self.find_step(-1),
            KeyCode::Enter | KeyCode::Down | KeyCode::F(3) if !shift => self.find_step(1),
            KeyCode::Up => self.find_step(-1),
            KeyCode::F(3) => self.find_step(-1),
            KeyCode::PageUp => self.scroll_by(self.page() as i64),
            KeyCode::PageDown => self.scroll_by(-(self.page() as i64)),
            _ => {}
        }
    }

    // ---------- list of all matches ----------

    pub(super) fn find_list_open(&mut self) {
        if self.find.hits.is_empty() {
            self.status_msg = Some(("No matches to list".into(), Instant::now()));
            return;
        }
        let sel = self.find.cur.unwrap_or(self.find.hits.len() - 1);
        self.overlay = Some(Overlay::FindList { sel });
        self.tui_dirty = true;
    }

    /// Rows of the match list around `sel` (one row per matching line), and the selected row.
    pub(super) fn find_list_rows(&self, sel: usize, height: usize) -> (Vec<MenuRow>, usize) {
        let n = self.find.hits.len();
        let half = height / 2;
        let start = sel.saturating_sub(half).min(n.saturating_sub(height));
        let end = (start + height).min(n);
        let rows = (start..end)
            .map(|i| {
                let h = self.find.hits[i];
                let text = self.screen.plain_abs(h.line);
                // Show the line from a little before the match.
                let from = h.start.saturating_sub(20);
                let snippet: String = text.chars().skip(from).take(200).collect();
                let lead = if from > 0 { "…" } else { "" };
                MenuRow { label: format!("{:>7}", h.line + 1), value: format!("{lead}{snippet}"), section: false }
            })
            .collect();
        (rows, sel - start)
    }

    pub(super) fn find_list_key(&mut self, k: KeyEvent, sel: usize) {
        let n = self.find.hits.len();
        let page = self.page().saturating_sub(6).max(1);
        let new = match k.code {
            KeyCode::Up => sel.saturating_sub(1),
            KeyCode::Down => (sel + 1).min(n.saturating_sub(1)),
            KeyCode::PageUp => sel.saturating_sub(page),
            KeyCode::PageDown => (sel + page).min(n.saturating_sub(1)),
            KeyCode::Home => 0,
            KeyCode::End => n.saturating_sub(1),
            KeyCode::Enter => {
                self.overlay = None;
                self.find_select(sel);
                return;
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = None;
                self.tui_dirty = true;
                return;
            }
            _ => sel,
        };
        self.overlay = Some(Overlay::FindList { sel: new });
        self.tui_dirty = true;
    }

    // ---------- filters ----------

    /// Set the "show only" and "hide" patterns. Errors leave the old filter in place.
    pub(super) fn set_filter(&mut self, show: Option<&str>, hide: Option<&str>) -> Result<String, String> {
        let show_s = show.map(|s| s.to_string()).unwrap_or_else(|| self.rend.cfg.show_only.clone());
        let hide_s = hide.map(|s| s.to_string()).unwrap_or_else(|| self.rend.cfg.hide.clone());
        let f = LineFilter { show: search::filter_regex(&show_s)?, hide: search::filter_regex(&hide_s)? };
        let was = self.filter.active();
        self.rend.cfg.show_only = show_s.trim().to_string();
        self.rend.cfg.hide = hide_s.trim().to_string();
        self.filter = f;
        self.filter_gen += 1;
        self.scroll = 0;
        self.raw_filter_changed(was);
        if self.find_open {
            self.find_recompute(false);
        }
        self.tui_dirty = true;
        let mut parts = Vec::new();
        if !self.rend.cfg.show_only.is_empty() {
            parts.push(format!("showing only /{}/", self.rend.cfg.show_only));
        }
        if !self.rend.cfg.hide.is_empty() {
            parts.push(format!("hiding /{}/", self.rend.cfg.hide));
        }
        Ok(if parts.is_empty() { "filter off: all lines shown".into() } else { format!("filter: {} (display only, the log keeps everything)", parts.join(", ")) })
    }

    /// Keep the raw terminal consistent when filtering starts or stops.
    fn raw_filter_changed(&mut self, was: bool) {
        if self.alt_active || !self.interactive {
            return;
        }
        let now = self.filter.active();
        if was && !now {
            if self.raw_live {
                self.raw.write_bytes(b"\r\x1b[2K");
            }
            self.raw_live = false;
            let cur = self.screen.cur.clone();
            self.raw.print_lines(&[], &cur);
        } else if !was && now {
            self.raw_live = !self.screen.cur.is_empty();
            self.raw_redraw_live();
        }
    }

    /// Redraw the unfinished line in raw mode while a filter is on.
    pub(super) fn raw_redraw_live(&mut self) {
        let cur = self.screen.cur.clone();
        let show = !cur.is_empty() && self.filter.pass(&ansi::strip(&cur));
        if show {
            self.raw.write_bytes(b"\r\x1b[2K");
            self.raw.write_bytes(cur.as_bytes());
            self.raw_live = true;
        } else if self.raw_live {
            self.raw.write_bytes(b"\r\x1b[2K");
            self.raw_live = false;
        }
    }

    /// Raw-mode output while a filter is on: whole lines that pass, notes always.
    pub(super) fn raw_filtered(&mut self, o: &Out, done: &[String]) {
        match o {
            Out::EndLine | Out::Info(_) => {
                if self.raw_live {
                    self.raw.write_bytes(b"\r\x1b[2K");
                    self.raw_live = false;
                }
                let n = done.len();
                for (i, l) in done.iter().enumerate() {
                    let is_info = matches!(o, Out::Info(_)) && i + 1 == n;
                    if is_info || self.filter.pass(&ansi::strip(l)) {
                        self.raw.write_bytes(l.as_bytes());
                        self.raw.write_bytes(b"\r\n");
                    }
                }
            }
            _ => self.raw_live_dirty = true,
        }
    }
}
