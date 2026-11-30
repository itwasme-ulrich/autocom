//! Port chooser: shown at start (when no port is given) and with Ctrl-T o.

use crate::config::Config;
use crate::port::{self, PortInfo};
use crate::ui::tui::{self, MenuRow};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use std::time::{Duration, Instant};

pub enum PickResult {
    None,
    Chosen(String),
    /// Watch this port's traffic instead of opening it
    Sniff(String),
    Cancel,
}

/// Connection settings chosen in the picker, before the port opens.
#[derive(Clone, Debug, PartialEq)]
pub struct Conn {
    pub baud: u32,
    pub data_bits: u8,
    pub parity: String,
    pub stop_bits: u8,
    pub flow: String,
    pub dtr: bool,
    pub rts: bool,
    pub autobaud: bool,
}

const BAUDS: [u32; 14] = [1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1000000, 2000000, 3000000];
const FRAMES: [(u8, &str, u8); 8] = [(8, "none", 1), (8, "even", 1), (8, "odd", 1), (8, "none", 2), (7, "even", 1), (7, "odd", 1), (7, "none", 1), (7, "none", 2)];
const FLOWS: [&str; 3] = ["none", "hardware", "software"];
/// Settings rows, in order
const ROWS: usize = 6;

impl Conn {
    /// "460800 8N1, autobaud"
    pub fn short(&self) -> String {
        let mut s = format!("{} {}", self.baud, self.frame());
        if self.flow != "none" {
            s.push_str(&format!(" {}", self.flow));
        }
        if self.autobaud {
            s.push_str(", autobaud");
        }
        s
    }

    pub fn from_config(c: &Config, baud: u32) -> Conn {
        Conn { baud, data_bits: c.data_bits, parity: c.parity.to_ascii_lowercase(), stop_bits: c.stop_bits, flow: c.flow.to_ascii_lowercase(), dtr: c.dtr, rts: c.rts, autobaud: c.autobaud.enabled }
    }

    pub fn apply(&self, c: &mut Config) {
        c.baud = self.baud;
        c.data_bits = self.data_bits;
        c.parity = self.parity.clone();
        c.stop_bits = self.stop_bits;
        c.flow = self.flow.clone();
        c.dtr = self.dtr;
        c.rts = self.rts;
        c.autobaud.enabled = self.autobaud;
    }

    /// Remember them in the profile, next to the port.
    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        use toml_edit::value;
        crate::config::set_values(
            path,
            vec![
                ("baud", value(self.baud as i64)),
                ("data_bits", value(self.data_bits as i64)),
                ("parity", value(self.parity.as_str())),
                ("stop_bits", value(self.stop_bits as i64)),
                ("flow", value(self.flow.as_str())),
                ("dtr", value(self.dtr)),
                ("rts", value(self.rts)),
                ("autobaud.enabled", value(self.autobaud)),
            ],
        )
    }

    pub fn frame(&self) -> String {
        format!("{}{}{}", self.data_bits, self.parity.chars().next().unwrap_or('n').to_ascii_uppercase(), self.stop_bits)
    }

    fn row(&self, i: usize) -> (&'static str, String) {
        let onoff = |b: bool| if b { "On" } else { "Off" }.to_string();
        match i {
            0 => ("Baud", format!("{}  (←→ or type it: Enter)", self.baud)),
            1 => ("Data, parity, stop", self.frame()),
            2 => ("Flow control", self.flow.clone()),
            3 => ("Autobaud", format!("{}  (follows the device when its speed changes)", onoff(self.autobaud))),
            4 => ("DTR", onoff(self.dtr)),
            _ => ("RTS", onoff(self.rts)),
        }
    }

    fn change(&mut self, i: usize, dir: i32) {
        let step = |n: usize, cur: usize| ((cur as i32 + dir).rem_euclid(n as i32)) as usize;
        match i {
            0 => {
                let cur = BAUDS.iter().position(|b| *b >= self.baud).unwrap_or(BAUDS.len() - 1);
                let cur = if BAUDS[cur] != self.baud && dir > 0 { cur.saturating_sub(1) } else { cur };
                self.baud = BAUDS[((cur as i32 + dir).clamp(0, BAUDS.len() as i32 - 1)) as usize];
            }
            1 => {
                let cur = FRAMES.iter().position(|(d, p, s)| *d == self.data_bits && *p == self.parity && *s == self.stop_bits).unwrap_or(0);
                let (d, p, s) = FRAMES[step(FRAMES.len(), cur)];
                (self.data_bits, self.parity, self.stop_bits) = (d, p.to_string(), s);
            }
            2 => {
                let cur = FLOWS.iter().position(|f| *f == self.flow).unwrap_or(0);
                self.flow = FLOWS[step(FLOWS.len(), cur)].to_string();
            }
            3 => self.autobaud = !self.autobaud,
            4 => self.dtr = !self.dtr,
            _ => self.rts = !self.rts,
        }
    }
}

pub struct Picker {
    pub ports: Vec<PortInfo>,
    pub sel: usize,
    pub edit: Option<(String, usize)>,
    preferred: String,
    last_scan: Instant,
    first: bool,
    pub conn: Conn,
    /// The settings changed in this picker
    pub conn_changed: bool,
    /// Keys go to the settings rows (Tab)
    on_settings: bool,
    set_sel: usize,
    /// Typing a baud
    baud_edit: Option<String>,
    pub at_start: bool,
    /// Ports that other programs have open: port name -> "flasher (pid 1234)"
    busy: Vec<(String, String)>,
}

impl Picker {
    pub fn new(preferred: &str, conn: Conn, at_start: bool) -> Picker {
        let mut p = Picker {
            ports: Vec::new(),
            sel: 0,
            edit: None,
            preferred: preferred.to_string(),
            last_scan: Instant::now(),
            first: true,
            conn,
            conn_changed: false,
            on_settings: false,
            set_sel: 0,
            baud_edit: None,
            at_start,
            busy: Vec::new(),
        };
        p.rescan();
        p
    }

    fn matches(&self, p: &PortInfo, want: &str) -> bool {
        p.name == want || p.by_id.as_deref() == Some(want)
    }

    pub fn rescan(&mut self) {
        let keep = self.ports.get(self.sel).map(|p| p.name.clone());
        self.ports = port::list_ports();
        self.last_scan = Instant::now();
        let names: Vec<String> = self.ports.iter().map(|p| p.name.clone()).collect();
        self.busy = crate::holders::find_all(&names)
            .into_iter()
            .map(|(p, h)| (p, h.iter().map(|h| format!("{} (pid {})", h.name, h.pid)).collect::<Vec<_>>().join(", ")))
            .collect();
        // Keep the last used port in the list even if it is not a USB device we can list (or is unplugged).
        let pref = self.preferred.clone();
        if !pref.is_empty() && pref != "auto" && !self.ports.iter().any(|p| self.matches(p, &pref)) {
            let present = port::resolve(&pref).is_some();
            if !self.ports.iter().any(|p| Some(p.name.clone()) == port::resolve(&pref)) {
                self.ports.push(PortInfo {
                    name: pref.clone(),
                    vid_pid: None,
                    serial: None,
                    product: Some(if present { "present".into() } else { "not present now, autocom will wait for it".into() }),
                    manufacturer: None,
                    by_id: None,
                });
            }
        }
        let want = if self.first { Some(self.preferred.clone()) } else { keep };
        if let Some(w) = want {
            let resolved = if self.first { port::resolve(&w) } else { None };
            if let Some(i) = self.ports.iter().position(|p| self.matches(p, &w) || resolved.as_deref() == Some(p.name.as_str())) {
                self.sel = i;
            }
        }
        self.first = false;
        if self.sel >= self.ports.len() {
            self.sel = self.ports.len().saturating_sub(1);
        }
    }

    /// Re-list ports once a second, so a device plugged in now shows up.
    pub fn tick(&mut self) -> bool {
        if self.edit.is_none() && self.last_scan.elapsed() >= Duration::from_secs(1) {
            let before: Vec<String> = self.ports.iter().map(|p| p.name.clone()).collect();
            self.rescan();
            let after: Vec<String> = self.ports.iter().map(|p| p.name.clone()).collect();
            return before != after;
        }
        false
    }

    /// The spec to remember: the stable /dev/serial/by-id link when there is one.
    fn spec_of(p: &PortInfo) -> String {
        p.by_id.clone().unwrap_or_else(|| p.name.clone())
    }

    pub fn key(&mut self, k: &KeyEvent) -> PickResult {
        if let Some(buf) = self.baud_edit.as_mut() {
            match k.code {
                KeyCode::Enter => {
                    match buf.trim().parse::<u32>() {
                        Ok(b) if b > 0 => {
                            self.conn.baud = b;
                            self.conn_changed = true;
                        }
                        _ => {}
                    }
                    self.baud_edit = None;
                }
                KeyCode::Esc => self.baud_edit = None,
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char(c) if c.is_ascii_digit() && buf.len() < 8 => buf.push(c),
                _ => {}
            }
            return PickResult::None;
        }
        if self.edit.is_none() {
            match k.code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.on_settings = !self.on_settings;
                    return PickResult::None;
                }
                KeyCode::Char('b') => {
                    self.on_settings = true;
                    self.set_sel = 0;
                    self.baud_edit = Some(String::new());
                    return PickResult::None;
                }
                _ => {}
            }
        }
        if self.on_settings && self.edit.is_none() {
            match k.code {
                KeyCode::Up | KeyCode::Char('k') => self.set_sel = self.set_sel.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => self.set_sel = (self.set_sel + 1).min(ROWS - 1),
                KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') => {
                    self.conn.change(self.set_sel, if k.code == KeyCode::Left { -1 } else { 1 });
                    self.conn_changed = true;
                }
                KeyCode::Enter if self.set_sel == 0 => self.baud_edit = Some(String::new()),
                KeyCode::Enter => {
                    self.conn.change(self.set_sel, 1);
                    self.conn_changed = true;
                }
                KeyCode::Esc | KeyCode::Char('q') => return PickResult::Cancel,
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return PickResult::Cancel,
                _ => {}
            }
            return PickResult::None;
        }
        if let Some((buf, cur)) = self.edit.as_mut() {
            let mut chars: Vec<char> = buf.chars().collect();
            match k.code {
                KeyCode::Enter => {
                    let t = buf.trim().to_string();
                    self.edit = None;
                    return if t.is_empty() { PickResult::None } else { PickResult::Chosen(t) };
                }
                KeyCode::Esc => {
                    self.edit = None;
                    return PickResult::None;
                }
                KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    chars.drain(..*cur);
                    *cur = 0;
                }
                KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                    chars.insert(*cur, c);
                    *cur += 1;
                }
                KeyCode::Backspace if *cur > 0 => {
                    *cur -= 1;
                    chars.remove(*cur);
                }
                KeyCode::Left => *cur = cur.saturating_sub(1),
                KeyCode::Right => *cur = (*cur + 1).min(chars.len()),
                _ => {}
            }
            *buf = chars.into_iter().collect();
            return PickResult::None;
        }
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.sel = (self.sel + 1).min(self.ports.len().saturating_sub(1)),
            KeyCode::Enter => {
                if let Some(p) = self.ports.get(self.sel) {
                    return PickResult::Chosen(Self::spec_of(p));
                }
            }
            KeyCode::Char('e') | KeyCode::Char('/') => {
                let v = if self.preferred == "auto" { String::new() } else { self.preferred.clone() };
                let n = v.chars().count();
                self.edit = Some((v, n));
            }
            KeyCode::Char('r') => self.rescan(),
            KeyCode::Char('s') if crate::sniff::supported() => {
                if let Some(p) = self.ports.get(self.sel) {
                    return PickResult::Sniff(Self::spec_of(p));
                }
            }
            KeyCode::Esc | KeyCode::Char('q') => return PickResult::Cancel,
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return PickResult::Cancel,
            _ => {}
        }
        PickResult::None
    }

    pub fn draw(&self, f: &mut Frame) {
        let mut rows: Vec<MenuRow> = Vec::new();
        for p in &self.ports {
            let mut v = String::new();
            if let Some((vid, pid)) = p.vid_pid {
                v.push_str(&format!("{vid:04x}:{pid:04x}  "));
            }
            if let Some(pr) = &p.product {
                v.push_str(pr);
                v.push_str("  ");
            }
            if let Some(sn) = &p.serial {
                v.push_str(&format!("sn {sn}"));
            }
            if self.matches(p, &self.preferred) {
                v.push_str("  (last used)");
            }
            if let Some((_, who)) = self.busy.iter().find(|(n, _)| *n == p.name) {
                v.push_str(&format!("  IN USE: {who}"));
            }
            rows.push(MenuRow { label: p.name.clone(), value: v, section: false });
        }
        let empty = rows.is_empty();
        if empty {
            rows.push(MenuRow { label: "No serial ports found. Plug in a device, the list refreshes by itself.".into(), value: String::new(), section: true });
        }
        let first_setting = rows.len() + 1;
        rows.push(MenuRow { label: format!("Connection settings ({}  Tab: {})", self.conn.short(), if self.on_settings { "back to the ports" } else { "change them" }), value: String::new(), section: true });
        for i in 0..ROWS {
            let (l, v) = self.conn.row(i);
            rows.push(MenuRow { label: l.into(), value: v, section: false });
        }
        let quit = if self.at_start { "Esc quit" } else { "Esc close" };
        let sniff = if crate::sniff::supported() { "  s sniff" } else { "" };
        let footer = if self.on_settings {
            format!("↑↓ select  ←→/Space change  Enter type baud  Tab ports  {quit}")
        } else {
            format!("↑↓ select  Enter connect  Tab settings  b baud  e type a port{sniff}  r refresh  {quit}")
        };
        let msg = format!("Last used: {}", self.preferred);
        let baud_edit = self.baud_edit.as_ref().map(|b| (b.as_str(), b.chars().count()));
        let edit = self.edit.as_ref().map(|(b, c)| (b.as_str(), *c)).or(baud_edit);
        let (rows, sel) = if self.baud_edit.is_some() {
            (vec![MenuRow { label: "Baud".into(), value: String::new(), section: false }], 0)
        } else if edit.is_some() {
            (vec![MenuRow { label: "Port".into(), value: String::new(), section: false }], 0)
        } else if self.on_settings {
            (rows, first_setting + self.set_sel)
        } else {
            (rows, if empty { usize::MAX } else { self.sel })
        };
        tui::draw_list_popup(f, "Choose a port", &rows, sel, edit, &footer, Some(&msg));
    }
}
