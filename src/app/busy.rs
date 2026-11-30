//! A port that another program has open: who has it (and ending it), and sniffing it instead.

use super::*;
use crate::holders::{self, Holder};

pub(super) struct Busy {
    pub port: String,
    pub items: Vec<Holder>,
    pub sel: usize,
    pub msg: Option<String>,
}

impl App {
    pub fn set_sniffing(&mut self) {
        self.sniffing = true;
    }

    /// The port could not be opened because another program has it.
    pub(super) fn port_busy(&mut self, path: String, items: Vec<Holder>) {
        if items.is_empty() {
            let why = if cfg!(windows) {
                "Windows does not say which program has it: close the other serial program (terminal, IDE monitor, flasher)"
            } else if holders::maybe_hidden() {
                "no program of yours has it; it may be another user's: sudo autocom --who PORT shows all"
            } else {
                "could not find which program has it"
            };
            self.note(&format!("{path} is in use. {why}"));
        } else {
            for h in &items {
                self.note(&format!("{path} is in use by {}", h.describe()));
            }
        }
        let hint = if crate::sniff::supported() { ", s watches its traffic instead" } else { "" };
        self.note(&format!("Ctrl-{} : then who shows them again (k ends one{hint})", self.prefix.to_ascii_uppercase()));
        if self.interactive && self.overlay.is_none() && !items.is_empty() {
            self.open_overlay(Overlay::Busy(Busy { port: path, items, sel: 0, msg: None }));
        }
    }

    /// `:who [port]`: who has the port open.
    pub(super) fn who(&mut self, port: &str) {
        let port = if port.is_empty() { self.cfg.port.clone() } else { port.to_string() };
        let items = holders::find(&port);
        let msg = items.is_empty().then(|| {
            if cfg!(windows) {
                "Nothing found (Windows only tells about autocom background sessions)".to_string()
            } else if holders::maybe_hidden() {
                "No program of yours has it open (sudo autocom --who PORT also shows other users)".to_string()
            } else {
                "No other program has it open".to_string()
            }
        });
        self.open_overlay(Overlay::Busy(Busy { port, items, sel: 0, msg }));
    }

    pub(super) fn busy_rows(b: &Busy) -> Vec<MenuRow> {
        let mut rows: Vec<MenuRow> = b
            .items
            .iter()
            .map(|h| {
                let mut label = format!("{} {}", h.pid, h.name);
                if let Some(s) = &h.session {
                    label.push_str(&format!(" [session {s}]"));
                }
                let mut v = String::new();
                if !h.user.is_empty() {
                    v.push_str(&format!("{}  ", h.user));
                }
                v.push_str(&h.cmd);
                MenuRow { label, value: v, section: false }
            })
            .collect();
        if rows.is_empty() {
            rows.push(MenuRow { label: "Nobody found".into(), value: String::new(), section: true });
        }
        rows
    }

    pub(super) fn busy_footer() -> &'static str {
        if crate::sniff::supported() {
            "↑↓ select  k end it  K force  s sniff instead  r refresh  Esc close"
        } else {
            "↑↓ select  k end it  K force  r refresh  Esc close"
        }
    }

    pub(super) fn busy_key(&mut self, k: KeyEvent) {
        let Some(Overlay::Busy(b)) = self.overlay.as_mut() else { return };
        match k.code {
            KeyCode::Up => b.sel = b.sel.saturating_sub(1),
            KeyCode::Down => b.sel = (b.sel + 1).min(b.items.len().saturating_sub(1)),
            KeyCode::Char('r') => {
                b.items = holders::find(&b.port);
                b.sel = b.sel.min(b.items.len().saturating_sub(1));
                b.msg = Some(if b.items.is_empty() { "Nobody has it now".into() } else { format!("{} program(s)", b.items.len()) });
            }
            KeyCode::Char(c @ ('k' | 'K')) => {
                let Some(h) = b.items.get(b.sel).cloned() else { return };
                let force = c == 'K';
                match holders::kill(h.pid, force) {
                    Err(e) => b.msg = Some(e),
                    Ok(()) => {
                        // Give it a moment to let go of the port.
                        let t = Instant::now();
                        while holders::running(h.pid) && t.elapsed() < Duration::from_millis(1500) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        let port = b.port.clone();
                        b.items = holders::find(&port);
                        b.sel = b.sel.min(b.items.len().saturating_sub(1));
                        let gone = !holders::running(h.pid) || cfg!(windows);
                        b.msg = Some(if gone {
                            format!("ended {} (pid {})", h.name, h.pid)
                        } else {
                            format!("{} (pid {}) is still running: K ends it at once", h.name, h.pid)
                        });
                        let free = b.items.is_empty();
                        if free {
                            self.close_overlay();
                            self.note(&format!("ended {} (pid {}); connecting to {port}", h.name, h.pid));
                            if self.sniffing {
                                self.stop_sniff();
                            } else {
                                self.port.send(PortCmd::Reopen(self.cfg.port.clone()));
                            }
                        }
                    }
                }
            }
            KeyCode::Char('s') if crate::sniff::supported() => {
                let port = b.port.clone();
                self.close_overlay();
                self.start_sniff(&port);
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => self.close_overlay(),
            _ => {}
        }
    }

    /// Watch the port's traffic through USB monitoring instead of opening it.
    pub(super) fn start_sniff(&mut self, port: &str) {
        if !crate::sniff::supported() {
            self.flash("sniffing works on Linux only");
            return;
        }
        let port = if port.is_empty() { self.cfg.port.clone() } else { port.to_string() };
        self.port.send(PortCmd::Quit);
        self.connected = false;
        self.sniffing = true;
        self.cfg.port = port.clone();
        self.port = crate::sniff::spawn(port, self.events.clone());
        self.tui_dirty = true;
    }

    /// Back to opening the port normally.
    pub(super) fn stop_sniff(&mut self) {
        if !self.sniffing {
            return;
        }
        self.port.send(PortCmd::Quit);
        self.sniffing = false;
        self.connected = false;
        let c = &self.cfg;
        let baud = if self.baud == 0 { c.baud } else { self.baud };
        self.port = crate::port::spawn(c.port.clone(), baud, self.line.clone(), c.reconnect.enabled, c.reconnect.interval_ms, c.reconnect.baud, self.events.clone());
        self.note(&format!("sniffing off; opening {}", self.cfg.port));
    }

    /// What the program that has the port sent: shown on its own line, marked with ».
    pub(super) fn sniffed(&mut self, t: Instant, data: &[u8]) {
        self.tx_bytes += data.len() as u64;
        let mut s = String::from("» ");
        for &b in data {
            match b {
                b'\r' => s.push_str("\\r"),
                b'\n' => s.push_str("\\n"),
                b'\t' => s.push_str("\\t"),
                0x20..=0x7e => s.push(b as char),
                _ => s.push_str(&format!("\\x{b:02x}")),
            }
        }
        let mut out = Vec::new();
        let st = crate::theme::get().sent;
        self.rend.info(t, &s, &st, &mut out);
        self.emit(out);
        self.tui_dirty = true;
    }
}
