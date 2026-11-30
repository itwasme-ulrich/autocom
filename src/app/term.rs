//! Terminal extras: the window title, the mouse (wheel, select and copy) and the timing view.

use super::*;
use crate::render::Out;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use std::io::Write;

/// A mouse selection on the full-screen view, in screen cells.
#[derive(Clone, Copy)]
pub(super) struct MouseSel {
    pub anchor: (u16, u16),
    pub head: (u16, u16),
    pub dragging: bool,
}

impl MouseSel {
    /// Start and end (inclusive) in reading order, as (column, row).
    pub fn range(&self) -> ((u16, u16), (u16, u16)) {
        let (a, b) = (self.anchor, self.head);
        if (a.1, a.0) <= (b.1, b.0) {
            (a, b)
        } else {
            (b, a)
        }
    }
    pub fn contains(&self, x: u16, y: u16) -> bool {
        let ((ax, ay), (bx, by)) = self.range();
        (y > ay || (y == ay && x >= ax)) && (y < by || (y == by && x <= bx))
    }
}

/// The text of a selection, read from what is on screen.
pub(super) fn selection_text(buf: &Buffer, sel: &MouseSel) -> String {
    let ((ax, ay), (bx, by)) = sel.range();
    let area = buf.area;
    let mut rows = Vec::new();
    for y in ay..=by.min(area.bottom().saturating_sub(1)) {
        let x0 = if y == ay { ax } else { 0 };
        let x1 = if y == by { bx } else { area.right().saturating_sub(1) };
        let mut s = String::new();
        let mut skip = 0;
        for x in x0..=x1.min(area.right().saturating_sub(1)) {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let sym = buf[(x, y)].symbol();
            // A wide character covers the next cell too.
            skip = unicode_width::UnicodeWidthStr::width(sym).saturating_sub(1);
            s.push_str(sym);
        }
        rows.push(s.trim_end().to_string());
    }
    rows.join("\n")
}

/// Show the selection by swapping colors.
pub(super) fn paint_selection(buf: &mut Buffer, sel: &MouseSel) {
    let area = buf.area;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if sel.contains(x, y) {
                let c = &mut buf[(x, y)];
                let st = c.style().add_modifier(Modifier::REVERSED);
                c.set_style(st);
            }
        }
    }
}

impl App {
    pub(super) fn toggle_timing(&mut self) {
        self.rend.cfg.timing = !self.rend.cfg.timing;
        if self.rend.cfg.timing {
            self.flash(&format!(
                "timing on: lines end with <bytes, first to last byte>, pauses of {} ms or more show as <+time> (Ctrl-T T turns it off)",
                self.rend.cfg.timing_gap_ms
            ));
        } else {
            self.flash("timing off");
        }
        self.tui_dirty = true;
    }

    /// Leave a background session running and close this window's view of it.
    pub(super) fn detach(&mut self) {
        if std::env::var_os(crate::session::ENV).is_none() {
            self.flash("not in a background session: start autocom with -S, then Ctrl-T D (or closing the window) leaves it running");
            return;
        }
        self.overlay = None;
        self.raw.flush();
        let mut o = std::io::stdout().lock();
        let _ = o.write_all(crate::session::DETACH_OSC);
        let _ = o.flush();
    }

    /// Open another port next to this one. Inside the panes view, ask it for a new pane; in a
    /// normal window, end here and go on as panes (same port, settings and screen) plus a new one.
    pub(super) fn open_pane(&mut self, down: bool) {
        if std::env::var_os("AUTOCOM_PANE").is_some() {
            self.raw.flush();
            let mut o = std::io::stdout().lock();
            let _ = write!(o, "\x1b]7766;split;{}\x07", if down { "down" } else { "right" });
            let _ = o.flush();
            drop(o);
            self.overlay = None;
            self.sync_screen_mode();
            return;
        }
        if self.replay.is_some() || !self.interactive {
            self.flash("panes are not available while replaying a log");
            return;
        }
        self.note(&format!("opening a second pane {}: this window goes on in the first pane", if down { "below" } else { "on the right" }));
        self.pane_request = Some(down);
        self.quit = true;
    }

    /// After `run`: the settings and lines a split window hands on.
    pub fn take_pane_request(&mut self) -> Option<PaneRequest> {
        let down = self.pane_request.take()?;
        let mut cfg = self.current_config();
        if let Some(p) = &self.port_name {
            cfg.port = p.clone();
        }
        cfg.ask_port = false;
        cfg.log.enabled = self.logger.path.is_some();
        let n = self.screen.len();
        let lines = (n.saturating_sub(5000)..n).map(|i| self.screen.line_at(i).into_owned()).collect();
        Some(PaneRequest { down, cfg, lines })
    }

    /// Lines from before a split, shown first (not logged again).
    pub fn preload<'a>(&mut self, lines: impl Iterator<Item = &'a str>) {
        let mut outs = Vec::new();
        for l in lines {
            outs.push(Out::Append(l.to_string()));
            outs.push(Out::EndLine);
        }
        self.emit(outs);
        self.raw.flush();
    }

    // ---------- window title ----------

    fn title_text(&self) -> String {
        if self.replay.is_some() {
            return "autocom: replay".into();
        }
        let name = self.port_name.clone().unwrap_or_else(|| self.cfg.port.clone());
        let short = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string();
        let mut t = format!("{short} {}", self.baud);
        if !self.connected {
            t.push_str(" (disconnected)");
        }
        if self.paused_from.is_some() {
            t.push_str(" paused");
        }
        t
    }

    /// Called from the main loop; writes the title only when it changes.
    pub(super) fn update_title(&mut self) {
        if !self.interactive || !self.rend.cfg.title {
            return;
        }
        let t = self.title_text();
        if t == self.title_last {
            return;
        }
        if !self.title_pushed {
            // Save the terminal's own title so it comes back when autocom ends.
            self.raw.write_bytes(b"\x1b[22;0t");
            self.title_pushed = true;
        }
        let clean: String = t.chars().filter(|c| !c.is_control()).collect();
        self.raw.write_bytes(format!("\x1b]0;{clean}\x07").as_bytes());
        self.title_last = t;
    }

    pub(super) fn restore_title(&mut self) {
        if self.title_pushed {
            self.raw.write_bytes(b"\x1b[23;0t");
            self.title_pushed = false;
            self.title_last.clear();
        }
    }

    pub(super) fn set_title_on(&mut self, on: bool) {
        self.rend.cfg.title = on;
        if !on {
            self.restore_title();
        }
        self.update_title();
    }

    // ---------- mouse ----------

    /// Mouse capture is on while the full-screen view is up (if enabled).
    pub(super) fn sync_mouse(&mut self) {
        let want = self.interactive && self.alt_active && self.cfg.input.mouse;
        if want == self.mouse_on {
            return;
        }
        self.raw.flush();
        if want {
            let _ = execute!(std::io::stdout(), crossterm::event::EnableMouseCapture);
        } else {
            let _ = execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
            self.sel = None;
        }
        self.mouse_on = want;
    }

    fn wheel(&mut self, up: bool) {
        let d = if up { 3 } else { -3 };
        self.tui_dirty = true;
        match &self.overlay {
            Some(Overlay::Help) => {
                self.help_scroll = (self.help_scroll as i64 - d).clamp(0, self.help_max as i64) as usize;
                return;
            }
            Some(Overlay::Info) => {
                self.info_scroll = (self.info_scroll as i64 - d).max(0) as usize;
                return;
            }
            Some(_) => {
                let code = if up { KeyCode::Up } else { KeyCode::Down };
                for _ in 0..3 {
                    self.overlay_key(KeyEvent::new(code, KeyModifiers::NONE));
                }
                return;
            }
            None => {}
        }
        if self.browse.is_some() {
            self.browse_move(d);
        } else {
            self.scroll_by(d);
        }
    }

    pub(super) fn mouse_event(&mut self, m: MouseEvent) {
        if !self.mouse_on {
            return;
        }
        let pos = (m.column, m.row);
        match m.kind {
            MouseEventKind::ScrollUp => self.wheel(true),
            MouseEventKind::ScrollDown => self.wheel(false),
            MouseEventKind::Down(MouseButton::Left) => {
                self.sel = Some(MouseSel { anchor: pos, head: pos, dragging: true });
                self.tui_dirty = true;
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(s) = self.sel.as_mut() {
                    s.head = pos;
                    self.tui_dirty = true;
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let Some(mut s) = self.sel else { return };
                s.head = pos;
                s.dragging = false;
                if s.anchor == s.head {
                    // A plain click only clears the selection.
                    self.sel = None;
                    self.tui_dirty = true;
                    return;
                }
                self.sel = Some(s);
                self.copy_selection();
            }
            MouseEventKind::Down(MouseButton::Right) if self.sel.is_some() => self.copy_selection(),
            _ => {}
        }
    }

    fn copy_selection(&mut self) {
        let (Some(s), Some(buf)) = (self.sel, self.frame.as_ref()) else { return };
        let text = selection_text(buf, &s);
        if text.trim().is_empty() {
            return;
        }
        match crate::clipboard::copy(&text) {
            Ok(how) => {
                let n = text.chars().count();
                let lines = text.lines().count();
                self.flash(&format!("copied {lines} line{}, {n} chars ({how})", if lines == 1 { "" } else { "s" }));
            }
            Err(e) => self.flash(&format!("copy failed: {e}")),
        }
        self.tui_dirty = true;
    }
}
