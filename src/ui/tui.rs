//! TUI drawing: output pane, status bar, input line, and popups (menu, help).

use std::borrow::Cow;
use crate::ansi;
use crate::render::Screen;
use crate::search::{find_in, Hit, LineFilter};
use regex::Regex;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthChar;

pub struct InputLine {
    pub buf: Vec<char>,
    pub cursor: usize,
    pub history: Vec<String>,
    pub hist_idx: Option<usize>,
    pub saved: Vec<char>,
}

impl InputLine {
    pub fn new() -> InputLine {
        InputLine { buf: Vec::new(), cursor: 0, history: Vec::new(), hist_idx: None, saved: Vec::new() }
    }
    pub fn text(&self) -> String {
        self.buf.iter().collect()
    }
    pub fn set(&mut self, s: &str) {
        self.buf = s.chars().collect();
        self.cursor = self.buf.len();
    }
    pub fn insert(&mut self, c: char) {
        self.buf.insert(self.cursor, c);
        self.cursor += 1;
    }
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.buf.remove(self.cursor);
        }
    }
    pub fn delete(&mut self) {
        if self.cursor < self.buf.len() {
            self.buf.remove(self.cursor);
        }
    }
    pub fn delete_word(&mut self) {
        while self.cursor > 0 && self.buf[self.cursor - 1] == ' ' {
            self.backspace();
        }
        while self.cursor > 0 && self.buf[self.cursor - 1] != ' ' {
            self.backspace();
        }
    }
    pub fn push_history(&mut self, s: &str, max: usize) {
        if !s.is_empty() && self.history.last().map(|l| l.as_str()) != Some(s) {
            self.history.push(s.to_string());
            if self.history.len() > max {
                self.history.remove(0);
            }
        }
        self.hist_idx = None;
    }
    pub fn up(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let idx = match self.hist_idx {
            None => {
                self.saved = self.buf.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.hist_idx = Some(idx);
        let s = self.history[idx].clone();
        self.set(&s);
    }
    pub fn down(&mut self) {
        match self.hist_idx {
            None => {}
            Some(i) if i + 1 >= self.history.len() => {
                self.hist_idx = None;
                self.buf = std::mem::take(&mut self.saved);
                self.cursor = self.buf.len();
            }
            Some(i) => {
                self.hist_idx = Some(i + 1);
                let s = self.history[i + 1].clone();
                self.set(&s);
            }
        }
    }
}

impl Default for InputLine {
    fn default() -> Self {
        Self::new()
    }
}

/// Highlight of one match inside a line: character range, and whether it is the selected match.
pub type Mark = (usize, usize, bool);

const MATCH: Style = Style::new().fg(Color::Black).bg(Color::Yellow);
const CURRENT: Style = Style::new().fg(Color::Black).bg(Color::LightRed).add_modifier(Modifier::BOLD);

/// Wrap one line (with SGR escapes) into rows of `width` cells, with search marks.
pub fn wrap(line: &str, width: usize, marks: &[Mark]) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut rows: Vec<Line<'static>> = Vec::new();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut col = 0usize;
    let mut idx = 0usize;
    for (text, base) in ansi::to_runs(line) {
        let mut cur = String::new();
        let mut cur_style = base;
        for c in text.chars() {
            let style = match marks.iter().find(|m| idx >= m.0 && idx < m.1) {
                Some(m) if m.2 => base.patch(CURRENT),
                Some(_) => base.patch(MATCH),
                None => base,
            };
            idx += 1;
            if style != cur_style && !cur.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut cur), cur_style));
            }
            cur_style = style;
            let (s, w) = if c == '\t' {
                let n = 8 - (col % 8);
                (" ".repeat(n), n)
            } else {
                (c.to_string(), c.width().unwrap_or(0))
            };
            if col + w > width && col > 0 {
                if !cur.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut cur), cur_style));
                }
                rows.push(Line::from(std::mem::take(&mut spans)));
                col = 0;
            }
            cur.push_str(&s);
            col += w;
        }
        if !cur.is_empty() {
            spans.push(Span::styled(cur, cur_style));
        }
    }
    rows.push(Line::from(spans));
    rows
}

/// What the output pane shows: a line filter and search highlights.
pub struct View<'a> {
    pub filter: Option<&'a LineFilter>,
    pub hl: Option<&'a Regex>,
    pub current: Option<Hit>,
    /// Text on the left, the same lines' bytes in hex on the right.
    pub split: bool,
    /// Wrap long lines (off: cut at the edge).
    pub wrap: bool,
    /// Bookmarked lines (absolute numbers, sorted)
    pub marks: &'a [u64],
    /// The line being looked at (bookmark browsing)
    pub cursor: Option<u64>,
}

impl View<'_> {
    pub fn visible(&self, plain: &str) -> bool {
        self.filter.is_none_or(|f| f.pass(plain))
    }
}

fn hex_style(b: u8) -> Style {
    match b {
        b'\r' | b'\n' => Style::default().fg(Color::DarkGray),
        0x20..=0x7e => Style::default().fg(Color::Gray),
        0x1b => Style::default().fg(Color::LightMagenta),
        0x00..=0x1f | 0x7f => Style::default().fg(Color::LightYellow),
        _ => Style::default().fg(Color::LightBlue),
    }
}

/// Bytes per row of the hex pane for a pane this wide.
pub fn hex_per_row(w: usize) -> usize {
    match w {
        0..=12 => 2,
        _ if w >= 16 * 3 => 16,
        _ if w >= 8 * 3 => 8,
        _ => (w.saturating_sub(1) / 3).max(2),
    }
}

/// Hex rows of one line's bytes.
fn hex_rows(bytes: &[u8], per_row: usize) -> Vec<Line<'static>> {
    if bytes.is_empty() {
        return vec![Line::raw("")];
    }
    bytes
        .chunks(per_row)
        .map(|c| {
            let mut spans = Vec::with_capacity(c.len() * 2);
            for (i, b) in c.iter().enumerate() {
                if i > 0 {
                    spans.push(Span::raw(if i == 8 { "  " } else { " " }));
                }
                spans.push(Span::styled(format!("{b:02x}"), hex_style(*b)));
            }
            Line::from(spans)
        })
        .collect()
}

fn line_width(l: &Line) -> usize {
    l.spans.iter().map(|s| unicode_width::UnicodeWidthStr::width(s.content.as_ref())).sum()
}

/// Widths of the text and hex panes in split view.
pub fn split_widths(width: usize) -> (usize, usize) {
    let per = if width >= 96 { 16 } else { 8 };
    let hex_w = (per * 3).min(width / 2);
    let text_w = width.saturating_sub(hex_w + 3).max(1);
    (text_w, hex_w)
}

/// One logical line as rows: wrapped text, or text and hex side by side.
fn line_rows(styled: &str, bytes: &[u8], width: usize, marks: &[Mark], split: bool, wrap_on: bool) -> Vec<Line<'static>> {
    let cut = |mut v: Vec<Line<'static>>| {
        if !wrap_on {
            v.truncate(1);
        }
        v
    };
    if !split {
        return cut(wrap(styled, width, marks));
    }
    let (tw, hw) = split_widths(width);
    let left = cut(wrap(styled, tw, marks));
    let right = hex_rows(bytes, hex_per_row(hw));
    let n = left.len().max(right.len());
    let sep = Style::default().fg(Color::DarkGray);
    (0..n)
        .map(|i| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut used = 0;
            if let Some(l) = left.get(i) {
                used = line_width(l);
                spans.extend(l.spans.iter().cloned());
            }
            spans.push(Span::raw(" ".repeat(tw.saturating_sub(used))));
            spans.push(Span::styled(" │ ", sep));
            if let Some(r) = right.get(i) {
                spans.extend(r.spans.iter().cloned());
            }
            Line::from(spans)
        })
        .collect()
}

/// Rows for the output pane, bottom aligned, `scroll` shown lines up from the end.
pub fn output_rows(screen: &Screen, width: usize, height: usize, scroll: usize, view: &View) -> Vec<Line<'static>> {
    let mut rows: Vec<Line<'static>> = Vec::new();
    let n = screen.len();
    let cur_plain = if screen.cur.is_empty() { None } else { Some(ansi::strip(&screen.cur)) };
    let first = screen.first_abs();
    let mut skip = scroll;
    let mut i = n + usize::from(cur_plain.is_some());
    if view.filter.is_none() {
        // Every line is shown: go straight to the first one in view.
        i = i.saturating_sub(skip);
        skip = 0;
    }
    while i > 0 && rows.len() < height {
        i -= 1;
        let (styled, plain, bytes): (Cow<str>, Cow<str>, Cow<[u8]>) = if i == n {
            (Cow::Borrowed(screen.cur.as_str()), Cow::Borrowed(cur_plain.as_deref().unwrap_or("")), Cow::Borrowed(&screen.cur_bytes[..]))
        } else {
            (screen.line_at(i), screen.plain_at(i), screen.bytes_at(i))
        };
        let (styled, plain, bytes) = (styled.as_ref(), plain.as_ref(), bytes.as_ref());
        if !view.visible(plain) {
            continue;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let abs = first + i as u64;
        let marks: Vec<Mark> = match view.hl {
            Some(re) => find_in(re, plain).into_iter().map(|(s, e)| (s, e, view.current.is_some_and(|h| h.line == abs && h.start == s))).collect(),
            None => Vec::new(),
        };
        let mut w = line_rows(styled, bytes, width, &marks, view.split, view.wrap);
        let marked = view.marks.binary_search(&abs).is_ok();
        let here = view.cursor == Some(abs);
        if marked || here {
            // Bookmarked line: a marker in the first column and a tinted background.
            let bg = if here { Style::default().bg(Color::Indexed(24)) } else { Style::default().bg(Color::Indexed(237)) };
            for (ri, row) in w.iter_mut().enumerate() {
                for sp in row.spans.iter_mut() {
                    sp.style = sp.style.patch(bg);
                }
                if ri == 0 {
                    let tag = if marked { "◆" } else { "▶" };
                    row.spans.insert(0, Span::styled(tag, Style::default().fg(crate::theme::get().accent).add_modifier(Modifier::BOLD).patch(bg)));
                }
                let used = line_width(row);
                if used < width {
                    row.spans.push(Span::styled(" ".repeat(width - used), bg));
                }
            }
        }
        w.append(&mut rows);
        rows = w;
    }
    if rows.len() > height {
        rows.drain(..rows.len() - height);
    }
    rows
}

/// The search bar at the bottom: query being edited and the text on the right ("3 of 17", flags).
pub struct SearchBar<'a> {
    pub input: &'a InputLine,
    pub info: String,
    pub error: bool,
}

pub struct StatusInfo {
    pub left: Vec<(String, Style)>,
    pub right: String,
}

pub fn draw_main(f: &mut Frame, screen: &Screen, scroll: usize, status: &StatusInfo, input: Option<&InputLine>, view: &View, search: Option<&SearchBar>) {
    let area = f.area();
    let input_h = if input.is_some() || search.is_some() { 1 } else { 0 };
    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(input_h)]).split(area);
    let mut out_area = chunks[0];
    if view.split && out_area.height > 2 {
        // Column titles for the split view.
        let (tw, hw) = split_widths(out_area.width as usize);
        let per = hex_per_row(hw);
        let head = Style::default().fg(Color::Black).bg(Color::Indexed(244));
        let left = format!(" Text{}", " ".repeat(tw.saturating_sub(5)));
        let right = format!(" Hex, {per} bytes per row (same line on the left)");
        let line = Line::from(vec![Span::styled(left, head), Span::styled(" │ ", head), Span::styled(format!("{right:<w$}", w = hw.saturating_sub(1)), head)]);
        f.render_widget(Paragraph::new(line).style(head), Rect::new(out_area.x, out_area.y, out_area.width, 1));
        out_area = Rect::new(out_area.x, out_area.y + 1, out_area.width, out_area.height - 1);
    }
    let rows = output_rows(screen, out_area.width as usize, out_area.height as usize, scroll, view);
    let pad = (out_area.height as usize).saturating_sub(rows.len());
    let mut lines: Vec<Line> = vec![Line::raw(""); pad];
    lines.extend(rows);
    f.render_widget(Paragraph::new(lines), out_area);

    // Status bar
    let bar = Style::default().bg(Color::Indexed(236)).fg(Color::Gray);
    let mut spans: Vec<Span> = Vec::new();
    for (t, st) in &status.left {
        spans.push(Span::styled(t.clone(), bar.patch(*st)));
    }
    let used: usize = status.left.iter().map(|(t, _)| unicode_width::UnicodeWidthStr::width(t.as_str())).sum();
    // A long message is cut to the room left rather than dropped.
    let room = (chunks[1].width as usize).saturating_sub(used + 1);
    let mut right = status.right.clone();
    if unicode_width::UnicodeWidthStr::width(right.as_str()) > room {
        right = if room >= 12 {
            let mut s = String::new();
            for c in right.chars() {
                if unicode_width::UnicodeWidthStr::width(s.as_str()) + unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) >= room {
                    break;
                }
                s.push(c);
            }
            s.push('…');
            s
        } else {
            String::new()
        };
    }
    let rw = unicode_width::UnicodeWidthStr::width(right.as_str());
    let gap = (chunks[1].width as usize).saturating_sub(used + rw);
    spans.push(Span::styled(" ".repeat(gap), bar));
    spans.push(Span::styled(right, bar.fg(Color::DarkGray)));
    f.render_widget(Paragraph::new(Line::from(spans)).style(bar), chunks[1]);

    if let Some(sb) = search {
        draw_search_bar(f, chunks[2], sb);
    } else if let Some(inp) = input {
        let prompt = Span::styled("> ", Style::default().fg(crate::theme::get().accent).add_modifier(Modifier::BOLD));
        let text: String = inp.buf.iter().collect();
        let w = chunks[2].width as usize;
        // Keep the cursor visible on long lines.
        let before: usize = inp.buf[..inp.cursor].iter().map(|c| c.width().unwrap_or(0)).sum();
        let avail = w.saturating_sub(3).max(1);
        let skip_cols = before.saturating_sub(avail);
        let mut shown = String::new();
        let mut col = 0;
        for c in text.chars() {
            let cw = c.width().unwrap_or(0);
            if col >= skip_cols {
                shown.push(c);
            }
            col += cw;
        }
        f.render_widget(Paragraph::new(Line::from(vec![prompt, Span::raw(shown)])), chunks[2]);
        f.set_cursor_position(Position::new(chunks[2].x + 2 + (before - skip_cols) as u16, chunks[2].y));
    }
}

fn draw_search_bar(f: &mut Frame, area: Rect, sb: &SearchBar) {
    let accent = crate::theme::get().accent;
    let prompt = "Find: ";
    let info_style = if sb.error { Style::default().fg(Color::LightRed) } else { Style::default().fg(Color::Gray) };
    let w = area.width as usize;
    // Keep at least half the bar for the query; cut the info text if needed.
    let room = w.saturating_sub(prompt.len() + (w / 2).min(40));
    let info: String = if unicode_width::UnicodeWidthStr::width(sb.info.as_str()) > room {
        let mut acc = String::new();
        for c in sb.info.chars() {
            if unicode_width::UnicodeWidthStr::width(acc.as_str()) + c.width().unwrap_or(0) >= room {
                break;
            }
            acc.push(c);
        }
        acc
    } else {
        sb.info.clone()
    };
    let iw = unicode_width::UnicodeWidthStr::width(info.as_str());
    let avail = w.saturating_sub(prompt.len() + iw + 2).max(1);
    let before: usize = sb.input.buf[..sb.input.cursor].iter().map(|c| c.width().unwrap_or(0)).sum();
    let skip_cols = before.saturating_sub(avail);
    let mut shown = String::new();
    let mut col = 0;
    for c in sb.input.buf.iter() {
        let cw = c.width().unwrap_or(0);
        if col >= skip_cols && col + cw <= skip_cols + avail {
            shown.push(*c);
        }
        col += cw;
    }
    let used = prompt.len() + unicode_width::UnicodeWidthStr::width(shown.as_str());
    let gap = w.saturating_sub(used + iw);
    let line = Line::from(vec![
        Span::styled(prompt, Style::default().fg(Color::Black).bg(accent).add_modifier(Modifier::BOLD)),
        Span::raw(shown),
        Span::raw(" ".repeat(gap)),
        Span::styled(info, info_style),
    ]);
    f.render_widget(Paragraph::new(line), area);
    f.set_cursor_position(Position::new(area.x + (prompt.len() + before - skip_cols) as u16, area.y));
}

/// Space for popups: one free row at the top, and the status bar, input line and one free row kept clear
/// at the bottom, so a popup never touches them.
fn popup_area(area: Rect) -> Rect {
    if area.height < 12 {
        return area;
    }
    Rect::new(area.x, area.y + 1, area.width, area.height - 5)
}

pub fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

pub struct MenuRow {
    pub label: String,
    pub value: String,
    pub section: bool,
}

/// A list popup: rows of label/value, one selected, optional edit line and footer.
/// First visible row of a list popup. The window only moves when the selection would leave it,
/// so moving back up after scrolling down works like any list. Remembered per popup title.
fn sticky_top(title: &str, sel: usize, list_h: usize, n: usize) -> usize {
    use std::sync::Mutex;
    static TOPS: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());
    let mut tops = TOPS.lock().unwrap_or_else(|e| e.into_inner());
    let key: String = title.chars().take(24).collect();
    let prev = tops.iter().find(|(k, _)| *k == key).map(|(_, t)| *t).unwrap_or(0);
    let mut top = prev;
    if list_h == 0 || sel == usize::MAX {
        top = top.min(n.saturating_sub(list_h.max(1)));
    } else if sel < top {
        top = sel;
    } else if sel >= top + list_h {
        top = sel + 1 - list_h;
    }
    top = top.min(n.saturating_sub(list_h));
    match tops.iter_mut().find(|(k, _)| *k == key) {
        Some(e) => e.1 = top,
        None => tops.push((key, top)),
    }
    top
}

pub fn draw_list_popup(f: &mut Frame, title: &str, rows: &[MenuRow], sel: usize, edit: Option<(&str, usize)>, footer: &str, msg: Option<&str>) {
    draw_list_popup_ex(f, title, rows, sel, edit, footer, msg, 84, 26);
}

/// Like `draw_list_popup`, with the popup width (0 = nearly full width) and label column width.
#[allow(clippy::too_many_arguments)]
pub fn draw_list_popup_ex(f: &mut Frame, title: &str, rows: &[MenuRow], sel: usize, edit: Option<(&str, usize)>, footer: &str, msg: Option<&str>, width: u16, label_w: usize) {
    let area = popup_area(f.area());
    let h = (rows.len() as u16 + 4 + u16::from(msg.is_some())).min(area.height);
    let width = if width == 0 { area.width.saturating_sub(4) } else { width };
    let popup = centered(area, width, h);
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(format!(" {title} "), Style::default().add_modifier(Modifier::BOLD)))
        .border_style(Style::default().fg(crate::theme::get().accent));
    let inner = block.inner(popup);
    f.render_widget(block, popup);
    let list_h = inner.height.saturating_sub(1 + u16::from(msg.is_some())) as usize;
    let first = sticky_top(title, sel, list_h, rows.len());
    // Values start after the longest label, so they line up (at most half the box).
    let longest = rows.iter().filter(|r| !r.section).map(|r| unicode_width::UnicodeWidthStr::width(r.label.as_str())).max().unwrap_or(0);
    let label_w = if label_w == 0 { 0 } else { label_w.max(longest + 2).min((inner.width as usize / 2).max(label_w)) };
    let mut lines: Vec<Line> = Vec::new();
    let mut cursor: Option<Position> = None;
    for (i, r) in rows.iter().enumerate().skip(first).take(list_h) {
        if r.section {
            lines.push(Line::from(Span::styled(format!(" {}", r.label), Style::default().fg(Color::DarkGray).add_modifier(Modifier::BOLD))));
            continue;
        }
        let selected = i == sel;
        let st = if selected { Style::default().bg(crate::theme::get().accent).fg(Color::Black) } else { Style::default() };
        let label = format!("  {:<w$}", r.label, w = label_w);
        let value = match (selected, edit) {
            (true, Some((buf, cur))) => {
                let col = inner.x as usize + label.chars().count() + buf.chars().take(cur).map(|c| c.width().unwrap_or(0)).sum::<usize>();
                cursor = Some(Position::new(col as u16, inner.y + (i - first) as u16));
                buf.to_string()
            }
            _ => {
                // Keep long values (paths) inside the box, showing their end.
                let room = (inner.width as usize).saturating_sub(label.chars().count() + 1);
                let n = r.value.chars().count();
                if n > room && room > 1 {
                    format!("…{}", r.value.chars().skip(n - room + 1).collect::<String>())
                } else {
                    r.value.clone()
                }
            }
        };
        let vst = if selected && edit.is_some() { Style::default().bg(Color::Indexed(237)).fg(Color::White) } else if selected { st } else { Style::default().fg(Color::Yellow) };
        let pad = (inner.width as usize).saturating_sub(label.chars().count() + unicode_width::UnicodeWidthStr::width(value.as_str()));
        lines.push(Line::from(vec![Span::styled(label, st), Span::styled(value, vst), Span::styled(" ".repeat(pad), st)]));
    }
    let list_area = Rect::new(inner.x, inner.y, inner.width, list_h as u16);
    f.render_widget(Paragraph::new(lines), list_area);
    let mut y = inner.y + list_h as u16;
    if let Some(m) = msg {
        f.render_widget(Paragraph::new(Line::from(Span::styled(format!(" {m}"), Style::default().fg(Color::LightYellow)))), Rect::new(inner.x, y, inner.width, 1));
        y += 1;
    }
    f.render_widget(Paragraph::new(Line::from(Span::styled(format!(" {footer}"), Style::default().fg(Color::DarkGray)))), Rect::new(inner.x, y.min(inner.y + inner.height.saturating_sub(1)), inner.width, 1));
    if let Some(p) = cursor {
        f.set_cursor_position(p);
    }
}

/// Scrollable text popup. Lines starting with "## " are headings. Returns the max scroll.
pub fn draw_text_popup(f: &mut Frame, title: &str, lines: &[String], scroll: usize) -> usize {
    let area = popup_area(f.area());
    let h = (lines.len() as u16 + 2).min(area.height).max(3);
    let widest = lines.iter().map(|l| unicode_width::UnicodeWidthStr::width(l.as_str())).max().unwrap_or(0) as u16;
    let popup = centered(area, (widest + 3).clamp(40, area.width.saturating_sub(2).max(40)), h);
    f.render_widget(Clear, popup);
    let accent = crate::theme::get().accent;
    let visible = h.saturating_sub(2) as usize;
    let max = lines.len().saturating_sub(visible);
    let scroll = scroll.min(max);
    let more = if max > 0 { format!(" {}/{} ↑↓ PgUp PgDn, Esc close ", scroll + visible.min(lines.len()), lines.len()) } else { " Esc close ".into() };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .title(Span::styled(format!(" {title} "), Style::default().add_modifier(Modifier::BOLD)))
        .title_bottom(Line::from(Span::styled(more, Style::default().fg(Color::DarkGray))))
        .border_style(Style::default().fg(accent));
    let text: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(visible)
        .map(|l| match l.strip_prefix("## ") {
            Some(hd) => Line::from(Span::styled(hd.to_string(), Style::default().fg(accent).add_modifier(Modifier::BOLD))),
            None => Line::raw(l.clone()),
        })
        .collect();
    f.render_widget(Paragraph::new(text).block(block), popup);
    max
}
