//! Bookmarks: mark lines and jump between them, and pausing the display (autoscroll off).

use super::*;

pub(super) struct Bookmark {
    /// Absolute line number (counted since start)
    pub line: u64,
    pub label: String,
}

impl App {
    /// The line a new bookmark goes on: the selected search match, the line at the bottom of a
    /// scrolled view, else the newest line.
    fn mark_target(&self) -> Option<u64> {
        if let Some(t) = self.browse {
            return Some(t);
        }
        if self.find_open {
            if let Some(h) = self.find.cur.and_then(|c| self.find.hits.get(c)) {
                return Some(h.line);
            }
        }
        if self.screen.is_empty() && self.screen.cur.is_empty() {
            return None;
        }
        if self.scroll > 0 {
            return Some(self.view_bottom_abs());
        }
        // The unfinished line counts once it shows something.
        Some(if self.screen.cur.is_empty() { self.screen.pushed.saturating_sub(1) } else { self.screen.pushed })
    }

    fn line_text(&self, abs: u64) -> String {
        if abs >= self.screen.pushed {
            return ansi::strip(&self.screen.cur);
        }
        self.screen.plain_abs(abs).into_owned()
    }

    fn drop_old_marks(&mut self) {
        let first = self.screen.first_abs();
        self.marks.retain(|m| m.line >= first);
    }

    /// Toggle a bookmark on the target line. `label` is optional text shown in the list.
    pub(super) fn mark_toggle(&mut self, label: &str) {
        self.drop_old_marks();
        let Some(line) = self.mark_target() else {
            self.flash("nothing to mark yet");
            return;
        };
        if let Some(i) = self.marks.iter().position(|m| m.line == line) {
            self.marks.remove(i);
            self.flash(&format!("bookmark removed from line {}", line + 1));
        } else {
            let pos = self.marks.iter().position(|m| m.line > line).unwrap_or(self.marks.len());
            self.marks.insert(pos, Bookmark { line, label: label.trim().to_string() });
            let text: String = self.line_text(line).chars().take(60).collect();
            let n = self.marks.len();
            self.flash(&format!("bookmark {} of {n} on line {}: {text}", pos + 1, line + 1));
        }
        self.tui_dirty = true;
    }

    /// Jump to the next (`dir` = 1, newer) or previous (-1, older) bookmark, wrapping around.
    pub(super) fn mark_jump(&mut self, dir: i64) {
        self.drop_old_marks();
        if self.marks.is_empty() {
            self.flash("no bookmarks (Ctrl-T M marks a line)");
            return;
        }
        let from = self.browse.unwrap_or_else(|| if self.scroll > 0 { self.view_bottom_abs() } else { self.screen.pushed + 1 });
        let idx = if dir > 0 { self.marks.iter().position(|m| m.line > from).unwrap_or(0) } else { self.marks.iter().rposition(|m| m.line < from).unwrap_or(self.marks.len() - 1) };
        self.mark_go(idx);
    }

    pub(super) fn mark_go(&mut self, idx: usize) {
        let Some(line) = self.marks.get(idx).map(|m| m.line) else { return };
        self.browse = Some(line);
        self.sync_screen_mode();
        self.scroll_to_line(line);
        let n = self.marks.len();
        let text: String = self.line_text(line).chars().take(60).collect();
        self.status_msg = Some((format!("Bookmark {} of {n}, line {}: {text}", idx + 1, line + 1), Instant::now()));
        self.tui_dirty = true;
    }

    pub(super) fn browse_close(&mut self) {
        self.browse = None;
        self.scroll = 0;
        self.sync_screen_mode();
        self.tui_dirty = true;
    }

    /// Keys while looking at a bookmark (the full-screen view stays until Esc).
    pub(super) fn browse_key(&mut self, k: KeyEvent) {
        self.tui_dirty = true;
        let page = self.page() as i64;
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => self.browse_close(),
            KeyCode::Char(']') | KeyCode::Char('n') | KeyCode::Tab => self.mark_jump(1),
            KeyCode::Char('[') | KeyCode::Char('p') | KeyCode::BackTab => self.mark_jump(-1),
            KeyCode::Char('m') | KeyCode::Char('M') | KeyCode::Char(' ') => self.mark_toggle(""),
            KeyCode::Char('l') | KeyCode::Char('B') => self.marks_list_open(),
            KeyCode::Up | KeyCode::Char('k') => self.browse_move(1),
            KeyCode::Down | KeyCode::Char('j') => self.browse_move(-1),
            KeyCode::PageUp => self.browse_move(page),
            KeyCode::PageDown => self.browse_move(-page),
            KeyCode::Home => self.browse_move(i64::MAX / 2),
            KeyCode::End => self.browse_close(),
            _ => {}
        }
    }

    /// Move the browse cursor `d` shown lines up (positive) or down.
    pub(super) fn browse_move(&mut self, d: i64) {
        let Some(cur) = self.browse else { return };
        let first = self.screen.first_abs();
        let n = self.screen.len() as u64;
        let mut line = cur;
        let mut left = d.unsigned_abs();
        while left > 0 {
            let next = if d > 0 {
                if line <= first {
                    break;
                }
                line - 1
            } else {
                if line + 1 >= first + n {
                    break;
                }
                line + 1
            };
            line = next;
            if !self.filter.active() || self.filter.pass(&self.screen.plain_abs(line)) {
                left -= 1;
            }
        }
        self.browse = Some(line);
        self.scroll_to_line(line);
    }

    /// Scroll so that `line` is on screen (kept where it is if already visible).
    pub(super) fn scroll_to_line(&mut self, line: u64) {
        let page = self.page();
        let after = self.visible_after(line);
        if after < self.scroll || after >= self.scroll + page.saturating_sub(1) {
            self.scroll = after.saturating_sub(page / 2);
        }
        self.last_pushed = self.screen.pushed;
        self.tui_dirty = true;
    }

    pub(super) fn marks_list_open(&mut self) {
        self.drop_old_marks();
        if self.marks.is_empty() {
            self.flash("no bookmarks (Ctrl-T M marks a line)");
            return;
        }
        let sel = match self.browse {
            Some(b) => self.marks.iter().position(|m| m.line >= b).unwrap_or(self.marks.len() - 1),
            None => self.marks.len() - 1,
        };
        self.open_overlay(Overlay::Marks { sel });
    }

    pub(super) fn marks_rows(&self) -> Vec<MenuRow> {
        self.marks
            .iter()
            .map(|m| {
                let text: String = self.line_text(m.line).chars().take(200).collect();
                let label = if m.label.is_empty() { String::new() } else { format!("[{}] ", m.label) };
                MenuRow { label: format!("{:>7}", m.line + 1), value: format!("{label}{text}"), section: false }
            })
            .collect()
    }

    pub(super) fn marks_list_key(&mut self, k: KeyEvent, sel: usize) {
        let n = self.marks.len();
        let new = match k.code {
            KeyCode::Up | KeyCode::Char('k') => sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => (sel + 1).min(n.saturating_sub(1)),
            KeyCode::Home => 0,
            KeyCode::End => n.saturating_sub(1),
            KeyCode::Enter => {
                self.overlay = None;
                self.mark_go(sel);
                return;
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if sel < n {
                    self.marks.remove(sel);
                }
                if self.marks.is_empty() {
                    self.close_overlay();
                    return;
                }
                sel.min(self.marks.len() - 1)
            }
            KeyCode::Char('D') => {
                self.marks.clear();
                self.close_overlay();
                self.flash("all bookmarks removed");
                return;
            }
            _ => {
                self.close_overlay();
                return;
            }
        };
        self.overlay = Some(Overlay::Marks { sel: new });
        self.tui_dirty = true;
    }

    /// `:mark [label]`, `:marks`, `:mark next|prev|clear`
    pub(super) fn mark_command(&mut self, name: &str, arg: &str) {
        match (name, arg) {
            ("marks", _) | (_, "list") => self.marks_list_open(),
            (_, "next" | "n") => self.mark_jump(1),
            (_, "prev" | "p") => self.mark_jump(-1),
            (_, "clear") => {
                self.marks.clear();
                self.flash("all bookmarks removed");
            }
            (_, label) => self.mark_toggle(label),
        }
    }

    // ---------- autoscroll ----------

    /// Autoscroll off: the view stops following new data (nothing is lost; the log goes on).
    pub(super) fn toggle_autoscroll(&mut self) {
        if self.paused_from.is_none() {
            // The note goes out first (it also closes an unfinished line), then output is held.
            self.flash("autoscroll off: the view is paused, data is still received and logged (Ctrl-T Space resumes)");
            self.raw.flush();
            self.paused_from = Some(self.screen.pushed);
        } else {
            let from = self.paused_from.take().unwrap_or(self.screen.pushed);
            let held = self.screen.pushed.saturating_sub(from);
            if !self.alt_active && self.interactive {
                self.reprint_since(from);
            }
            self.scroll = 0;
            self.flash(&format!("autoscroll on ({held} lines arrived while paused)"));
        }
        self.tui_dirty = true;
    }
}
