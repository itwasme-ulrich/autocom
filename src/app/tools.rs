//! Triggers, file sending, replay control, statistics and the session info window,
//! and the command prompt (Ctrl-T :).

use super::*;
use crate::port::ModemLines;
use crate::transfer::{self, TransferEvent};
use std::collections::VecDeque;

/// Counters for the info window.
pub(super) struct Stats {
    pub start: Instant,
    pub rx_lines: u64,
    pub suspect: u64,
    pub reconnects: u32,
    pub opened_at: Option<Instant>,
    pub last_rx: Option<Instant>,
    pub longest_gap: Duration,
    pub rx_peak: f64,
    pub tx_peak: f64,
    /// (time, rx total, tx total) samples for the rate over the last seconds
    samples: VecDeque<(Instant, u64, u64)>,
    pub errors: u32,
    pub last_error: String,
    pub triggers_fired: u64,
}

impl Stats {
    pub fn new() -> Stats {
        Stats {
            start: Instant::now(),
            rx_lines: 0,
            suspect: 0,
            reconnects: 0,
            opened_at: None,
            last_rx: None,
            longest_gap: Duration::ZERO,
            rx_peak: 0.0,
            tx_peak: 0.0,
            samples: VecDeque::new(),
            errors: 0,
            last_error: String::new(),
            triggers_fired: 0,
        }
    }

    /// Bytes that are not text: control bytes other than tab, CR, LF, ESC, BS, BEL, and bytes that
    /// never appear in UTF-8. A high count usually means a wrong baud rate or binary data.
    pub fn count_suspect(&mut self, data: &[u8]) {
        self.suspect += data.iter().filter(|&&b| matches!(b, 0x00..=0x06 | 0x0e..=0x1a | 0x1c..=0x1f | 0x7f | 0xc0 | 0xc1 | 0xf5..=0xff | 0x0b | 0x0c)).count() as u64;
        self.rx_lines += data.iter().filter(|&&b| b == b'\n').count() as u64;
    }

    pub fn sample(&mut self, rx: u64, tx: u64) {
        let now = Instant::now();
        if self.samples.back().is_some_and(|s| now.duration_since(s.0) < Duration::from_millis(250)) {
            return;
        }
        self.samples.push_back((now, rx, tx));
        while self.samples.front().is_some_and(|s| now.duration_since(s.0) > Duration::from_secs(5)) {
            self.samples.pop_front();
        }
        let (r, t) = self.rates();
        self.rx_peak = self.rx_peak.max(r);
        self.tx_peak = self.tx_peak.max(t);
    }

    /// Bytes per second over the last ~2 seconds.
    pub fn rates(&self) -> (f64, f64) {
        let Some(last) = self.samples.back() else { return (0.0, 0.0) };
        let first = self.samples.iter().find(|s| last.0.duration_since(s.0) <= Duration::from_secs(2)).unwrap_or(last);
        let dt = last.0.duration_since(first.0).as_secs_f64();
        if dt < 0.2 {
            return (0.0, 0.0);
        }
        ((last.1 - first.1) as f64 / dt, (last.2 - first.2) as f64 / dt)
    }
}

pub(super) fn human_bytes(n: f64) -> String {
    if n >= 1024.0 * 1024.0 {
        format!("{:.2} MiB", n / 1024.0 / 1024.0)
    } else if n >= 1024.0 {
        format!("{:.1} KiB", n / 1024.0)
    } else {
        format!("{n:.0} B")
    }
}

pub(super) fn human_dur(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h {:02}m {:02}s", s / 3600, s / 60 % 60, s % 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{:.1} s", d.as_secs_f64())
    }
}

/// Replay state shown in the status bar and info window.
pub(super) struct ReplayState {
    pub done: u64,
    pub total: u64,
    pub paused: bool,
    pub speed: f64,
}

impl App {
    // ---------- triggers ----------

    pub(super) fn run_triggers(&mut self, data: &[u8], t: Instant) {
        let fired = self.triggers.feed(data, t);
        for i in fired {
            let Some(tr) = self.triggers.list.get(i) else { continue };
            let c = tr.cfg.clone();
            self.stats.triggers_fired += 1;
            if c.bell {
                if self.alt_active {
                    let _ = std::io::Write::write_all(&mut std::io::stdout(), b"\x07");
                } else {
                    self.raw.write_bytes(b"\x07");
                }
            }
            if !c.note.is_empty() {
                self.note_styled(&format!("Trigger: {}", c.note), &crate::theme::get().autobaud);
            }
            if c.send.is_empty() && c.command.is_empty() && c.shell.is_empty() {
                continue;
            }
            if c.delay_ms > 0 {
                let tx = self.events.clone();
                let ms = c.delay_ms;
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(ms));
                    let _ = tx.send(AppEvent::TriggerDue(i));
                });
            } else {
                self.trigger_action(i);
            }
        }
    }

    pub(super) fn trigger_action(&mut self, i: usize) {
        let Some(c) = self.triggers.list.get(i).map(|t| t.cfg.clone()) else { return };
        let label = format!("trigger /{}/", c.pattern);
        self.run_action(&label, &c.send, &c.command, &c.shell);
    }

    /// `:trigger` command: list, on, off, reset, clear, add PATTERN => TEXT, del N.
    pub(super) fn trigger_command(&mut self, arg: &str) {
        let (sub, rest) = arg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
        match sub {
            "" | "list" => {
                if self.triggers.list.is_empty() {
                    self.note("No triggers. Add one: :trigger add Hit any key => \\r   (or [[triggers]] in the settings file)");
                    return;
                }
                let state = if self.triggers.enabled { "on" } else { "off" };
                self.note(&format!("Triggers ({state}):"));
                let lines: Vec<String> = self.triggers.list.iter().enumerate().map(|(i, t)| format!("  {}. /{}/ -> {}  (fired {}){}", i + 1, t.cfg.pattern, describe_action(&t.cfg), t.count, if t.cfg.enabled { "" } else { "  [disabled]" })).collect();
                for l in lines {
                    self.note(&l);
                }
            }
            "on" | "off" => {
                self.triggers.enabled = sub == "on";
                self.flash(&format!("triggers {sub}"));
            }
            "reset" => {
                self.triggers.reset();
                self.flash("triggers reset (\"once\" triggers can fire again)");
            }
            "clear" => {
                self.triggers.list.clear();
                self.flash("all triggers removed (not saved until :save)");
            }
            "del" | "rm" => match rest.parse::<usize>() {
                Ok(n) if n >= 1 && n <= self.triggers.list.len() => {
                    let t = self.triggers.list.remove(n - 1);
                    self.flash(&format!("trigger /{}/ removed", t.cfg.pattern));
                }
                _ => self.flash("usage: :trigger del N  (numbers from :trigger list)"),
            },
            "add" => {
                // PATTERN => TEXT sends TEXT;  PATTERN => :command runs a command;  PATTERN => !program runs it
                let Some((pat, act)) = rest.split_once("=>") else {
                    self.flash("usage: :trigger add PATTERN => TEXT   (or => :command, => !program, => note: message)");
                    return;
                };
                let (pat, act) = (pat.trim(), act.trim());
                let mut c = config::TriggerCfg { pattern: pat.to_string(), ..Default::default() };
                if let Some(cmd) = act.strip_prefix(':') {
                    c.command = format!(":{cmd}");
                } else if let Some(sh) = act.strip_prefix('!') {
                    c.shell = sh.trim().to_string();
                } else if let Some(n) = act.strip_prefix("note:") {
                    c.note = n.trim().to_string();
                    c.bell = true;
                } else {
                    c.send = act.to_string();
                }
                let d = describe_action(&c);
                match self.triggers.add(c) {
                    Ok(()) => self.flash(&format!("trigger added: /{pat}/ -> {d} (not saved until :save)")),
                    Err(e) => self.flash(&format!("bad pattern: {e}")),
                }
            }
            _ => self.flash("usage: :trigger [list | on | off | add PATTERN => TEXT | del N | reset | clear]"),
        }
    }

    // ---------- sending files ----------

    pub(super) fn start_send_file(&mut self, arg: &str, xmodem: bool, one_k: bool) {
        if let Some(t) = &self.transfer {
            self.flash(&format!("{} is running ({}%); Ctrl-T f cancels it", t.what, t.percent()));
            return;
        }
        let path = arg.trim().trim_matches('"');
        if path.is_empty() {
            self.flash(if xmodem { "usage: :xmodem FILE  (:xmodem1k FILE for 1K blocks)" } else { "usage: :sendfile FILE" });
            return;
        }
        if !self.connected {
            self.flash("Not connected: choose a port first (Ctrl-T o)");
            return;
        }
        let p = crate::log::expand_tilde(path);
        let data = match std::fs::read(&p) {
            Ok(d) => d,
            Err(e) => {
                self.note_styled(&format!("Cannot read {}: {e}", p.display()), &crate::theme::get().error);
                return;
            }
        };
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
        let what = if xmodem { format!("XMODEM{} {name}", if one_k { "-1K" } else { "" }) } else { format!("Sending {name}") };
        let mut t = if xmodem {
            transfer::send_xmodem(data, one_k, self.port.clone(), self.events.clone(), what.clone())
        } else {
            transfer::send_text(data, self.cfg.input.enter.bytes().to_vec(), self.cfg.input.char_delay_ms, self.cfg.input.line_delay_ms, self.port.clone(), self.events.clone(), what.clone())
        };
        t.what = what.clone();
        let size = t.total;
        self.transfer = Some(t);
        let key = if xmodem { "X" } else { "f" };
        self.note(&format!("{what}: {size} bytes (Ctrl-T {key} to cancel)"));
    }

    pub(super) fn cancel_transfer(&mut self) {
        if let Some(t) = &self.transfer {
            t.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            self.flash(&format!("cancelling {}", t.what));
        }
    }

    pub(super) fn transfer_event(&mut self, e: TransferEvent) {
        match e {
            TransferEvent::Progress { done, total } => {
                if let Some(t) = self.transfer.as_mut() {
                    t.done = done;
                    t.total = total;
                }
                self.tui_dirty = true;
            }
            TransferEvent::Info(m) => self.note(&m),
            TransferEvent::Done(m) => {
                let secs = self.transfer.take().map(|t| t.started.elapsed().as_secs_f64()).unwrap_or(0.0);
                self.note(&format!("{m} in {secs:.1} s"));
            }
            TransferEvent::Failed(m) => {
                self.transfer = None;
                self.note_styled(&m, &crate::theme::get().error);
            }
        }
    }

    /// Paste with pauses between characters or lines, if configured.
    pub(super) fn paste_slow(&mut self, text: &str) -> bool {
        if self.cfg.input.char_delay_ms == 0 && self.cfg.input.line_delay_ms == 0 || self.transfer.is_some() || !self.connected {
            return false;
        }
        let mut t = transfer::send_text(text.as_bytes().to_vec(), self.cfg.input.enter.bytes().to_vec(), self.cfg.input.char_delay_ms, self.cfg.input.line_delay_ms, self.port.clone(), self.events.clone(), "Paste".into());
        t.what = "Paste".into();
        self.transfer = Some(t);
        true
    }

    // ---------- other commands ----------

    pub(super) fn reset_pulse(&mut self, ms: Option<u64>) {
        let ms = ms.unwrap_or(self.cfg.input.reset_ms).clamp(1, 10_000);
        let l = self.cfg.input.reset_line.clone();
        let (dtr, rts) = (l == "dtr" || l == "both", l == "rts" || l == "both");
        self.port.send(PortCmd::Pulse { dtr, rts, ms });
        self.flash(&format!("reset: {} off for {ms} ms", l.to_uppercase()));
    }

    /// Save the scrollback (as shown, colors removed) to a file.
    pub(super) fn write_scrollback(&mut self, arg: &str) {
        let name = if arg.trim().is_empty() { chrono::Local::now().format("autocom_screen_%Y%m%d_%H%M%S.txt").to_string() } else { arg.trim().to_string() };
        let p = crate::log::expand_tilde(&name);
        let mut s = String::new();
        let mut n = 0;
        for i in 0..self.screen.len() {
            let l = self.screen.plain_at(i);
            if self.filter.active() && !self.filter.pass(&l) {
                continue;
            }
            s.push_str(&l);
            s.push('\n');
            n += 1;
        }
        if !self.screen.cur.is_empty() {
            s.push_str(&ansi::strip(&self.screen.cur));
            s.push('\n');
            n += 1;
        }
        match std::fs::write(&p, s) {
            Ok(()) => self.note(&format!("Saved {n} lines to {}", p.display())),
            Err(e) => self.note_styled(&format!("Cannot write {}: {e}", p.display()), &crate::theme::get().error),
        }
    }

    pub(super) fn replay_command(&mut self, cmd: &str, arg: &str) {
        let Some(r) = self.replay.as_mut() else {
            self.flash("not replaying (start with: autocom --replay FILE.raw)");
            return;
        };
        match cmd {
            "pause" => {
                r.paused = !r.paused;
                let p = r.paused;
                self.port.send(PortCmd::Pause(p));
                self.flash(if p { "replay paused (Ctrl-T p to resume)" } else { "replay resumed" });
            }
            _ => match arg.trim().trim_end_matches('x').parse::<f64>() {
                Ok(s) if s > 0.0 => {
                    r.speed = s;
                    self.port.send(PortCmd::Speed(s));
                    self.flash(&format!("replay speed {s}x"));
                }
                _ => self.flash("usage: :speed 4   (0.5 = half speed)"),
            },
        }
    }

    // ---------- command prompt ----------

    pub(super) fn open_prompt(&mut self, prefill: &str) {
        let mut input = InputLine::new();
        input.set(prefill);
        input.history = self.input.history.iter().filter(|h| h.starts_with(':')).map(|h| h[1..].to_string()).collect();
        self.open_overlay(Overlay::Prompt { input });
    }

    pub(super) fn prompt_key(&mut self, k: KeyEvent, mut input: InputLine) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => {
                self.close_overlay();
                return;
            }
            KeyCode::Enter => {
                let cmd = input.text();
                self.close_overlay();
                if !cmd.trim().is_empty() {
                    self.input.push_history(&format!(":{}", cmd.trim()), self.cfg.input.history);
                    self.colon_command(cmd.trim().trim_start_matches(':'));
                }
                return;
            }
            KeyCode::Char(c) if ctrl => match c {
                'u' => input.set(""),
                'w' => input.delete_word(),
                'c' => {
                    self.close_overlay();
                    return;
                }
                _ => {}
            },
            KeyCode::Char(c) => input.insert(c),
            KeyCode::Backspace => input.backspace(),
            KeyCode::Delete => input.delete(),
            KeyCode::Left => input.cursor = input.cursor.saturating_sub(1),
            KeyCode::Right => input.cursor = (input.cursor + 1).min(input.buf.len()),
            KeyCode::Home => input.cursor = 0,
            KeyCode::End => input.cursor = input.buf.len(),
            KeyCode::Up => input.up(),
            KeyCode::Down => input.down(),
            KeyCode::Tab => {
                // Complete a file name after commands that take one.
                let t = input.text();
                if let Some(done) = complete_path(&t) {
                    input.set(&done);
                }
            }
            _ => {}
        }
        self.overlay = Some(Overlay::Prompt { input });
        self.tui_dirty = true;
    }

    // ---------- info window ----------

    pub(super) fn info_lines(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        let now = Instant::now();
        v.push("## Port".into());
        let name = self.port_name.clone().unwrap_or_else(|| self.cfg.port.clone());
        v.push(format!("  Device        {name}{}", if self.connected { "" } else { "   (not connected)" }));
        if let Some(pi) = self.port_info.as_ref() {
            if let Some((vid, pid)) = pi.vid_pid {
                v.push(format!("  USB           {vid:04x}:{pid:04x}  {} {}", pi.manufacturer.clone().unwrap_or_default(), pi.product.clone().unwrap_or_default()));
            }
            if let Some(s) = &pi.serial {
                v.push(format!("  Serial no.    {s}"));
            }
            if let Some(b) = &pi.by_id {
                v.push(format!("  Stable path   {b}"));
            }
        }
        v.push(format!("  Settings      {} {}  flow {}", self.baud, self.line.short(), self.cfg.flow));
        let onoff = |b: bool| if b { "on" } else { "off" };
        v.push(format!("  Output lines  DTR {}  RTS {}", onoff(self.dtr), onoff(self.rts)));
        match &self.modem {
            Some(m) => {
                let f = |x: Option<bool>| x.map(|b| if b { "on" } else { "off" }).unwrap_or("?");
                v.push(format!("  Input lines   CTS {}  DSR {}  CD {}  RI {}", f(m.cts), f(m.dsr), f(m.cd), f(m.ri)));
            }
            None => v.push("  Input lines   (not available)".into()),
        }
        if let Some(t) = self.stats.opened_at {
            v.push(format!("  Connected for {}", human_dur(now.duration_since(t))));
        }
        v.push(format!("  Reconnects    {}", self.stats.reconnects));
        v.push(String::new());
        v.push("## Traffic".into());
        let (rr, tr) = self.stats.rates();
        v.push(format!("  Received      {}  ({} lines)", human_bytes(self.rx_bytes as f64), self.stats.rx_lines));
        v.push(format!("  Sent          {}", human_bytes(self.tx_bytes as f64)));
        v.push(format!("  Rate now      in {}/s   out {}/s", human_bytes(rr), human_bytes(tr)));
        v.push(format!("  Peak rate     in {}/s   out {}/s", human_bytes(self.stats.rx_peak), human_bytes(self.stats.tx_peak)));
        if self.baud > 0 {
            let cap = self.baud as f64 / 10.0;
            v.push(format!("  Line load     {:.0}% of {} at {} baud", rr / cap * 100.0, human_bytes(cap), self.baud));
        }
        let pct = if self.rx_bytes > 0 { self.stats.suspect as f64 * 100.0 / self.rx_bytes as f64 } else { 0.0 };
        v.push(format!("  Non-text      {} bytes ({pct:.2}%)  high = wrong baud or binary data", self.stats.suspect));
        match self.stats.last_rx {
            Some(t) => v.push(format!("  Last data     {} ago", human_dur(now.duration_since(t)))),
            None => v.push("  Last data     nothing received yet".into()),
        }
        v.push(format!("  Longest quiet {}", human_dur(self.stats.longest_gap)));
        v.push(String::new());
        v.push("## Autobaud".into());
        v.push(format!("  State         {}", if !self.det.cfg.enabled { "off" } else if self.det.is_scanning() { "scanning" } else { "on" }));
        v.push(format!("  Baud changes  {}", self.det.switches));
        v.push(format!("  Scan list     {}", config::baud_list_string(&self.det.cfg.scan)));
        v.push(format!("  Markers       {}", self.det.cfg.markers.len()));
        v.push(String::new());
        v.push("## Session".into());
        v.push(format!("  Running for   {}", human_dur(now.duration_since(self.stats.start))));
        v.push(format!("  Scrollback    {} of {} lines in memory", self.screen.mem_len(), self.screen.max));
        match self.screen.disk_history() {
            Some((n, size)) => v.push(format!("  History file  {n} older lines, {} (removed when autocom ends)", human_bytes(size as f64))),
            None => v.push("  History file  off (only the lines in memory are kept)".into()),
        }
        v.push(format!("  Log           {}", self.logger.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "off".into())));
        v.push(format!("  Profile       {}", self.target_profile().map(|p| p.display().to_string()).unwrap_or_else(|| "-".into())));
        v.push(format!("  Triggers      {} ({}), fired {} times", self.triggers.list.len(), if self.triggers.enabled { "on" } else { "off" }, self.stats.triggers_fired));
        if self.filter.active() {
            v.push(format!("  Filter        show /{}/  hide /{}/", self.rend.cfg.show_only, self.rend.cfg.hide));
        }
        if self.share.active() {
            v.push(format!("  Sharing       {} {}  ({} TCP client(s))", self.share.tcp_label().unwrap_or(""), self.share.pty_label().unwrap_or(""), self.share.clients()));
        }
        if let Some(t) = &self.transfer {
            v.push(format!("  Transfer      {} {}%  ({} of {})", t.what, t.percent(), human_bytes(t.done as f64), human_bytes(t.total as f64)));
        }
        if let Some(r) = &self.replay {
            v.push(format!("  Replay        {}% at {}x{}", (r.done * 100).checked_div(r.total).unwrap_or(0), r.speed, if r.paused { " (paused)" } else { "" }));
        }
        if self.stats.errors > 0 {
            v.push(format!("  Port errors   {}  last: {}", self.stats.errors, self.stats.last_error));
        }
        v
    }

    pub(super) fn modem_update(&mut self, m: ModemLines) {
        self.modem = Some(m);
        self.tui_dirty = true;
    }
}

fn describe_action(c: &config::TriggerCfg) -> String {
    let mut v = Vec::new();
    if !c.send.is_empty() {
        v.push(format!("send \"{}\"", c.send));
    }
    if !c.command.is_empty() {
        v.push(c.command.clone());
    }
    if !c.shell.is_empty() {
        v.push(format!("run {}", c.shell));
    }
    if !c.note.is_empty() {
        v.push(format!("note \"{}\"", c.note));
    }
    if c.bell {
        v.push("bell".into());
    }
    if c.once {
        v.push("once".into());
    }
    if c.delay_ms > 0 {
        v.push(format!("after {} ms", c.delay_ms));
    }
    v.join(", ")
}

/// "sendfile fw/ap" -> "sendfile fw/app.bin" when there is a single match (or the common prefix).
fn complete_path(t: &str) -> Option<String> {
    let (cmd, path) = t.split_once(' ')?;
    if !matches!(cmd, "sendfile" | "xmodem" | "xmodem1k" | "write" | "log") {
        return None;
    }
    let p = crate::log::expand_tilde(path);
    let (dir, stem) = if path.ends_with('/') || path.ends_with('\\') { (p.clone(), String::new()) } else { (p.parent().map(|d| d.to_path_buf()).unwrap_or_default(), p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()) };
    let rd = std::fs::read_dir(if dir.as_os_str().is_empty() { std::path::Path::new(".") } else { &dir }).ok()?;
    let mut names: Vec<(String, bool)> = rd.filter_map(|e| e.ok()).map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir())).filter(|(n, _)| n.starts_with(&stem)).collect();
    if names.is_empty() {
        return None;
    }
    names.sort();
    let common = names.iter().skip(1).fold(names[0].0.clone(), |acc, (n, _)| acc.chars().zip(n.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a).collect());
    let mut done = common;
    if names.len() == 1 && names[0].1 {
        done.push(std::path::MAIN_SEPARATOR);
    }
    let base = &path[..path.len() - stem.len()];
    Some(format!("{cmd} {base}{done}"))
}
