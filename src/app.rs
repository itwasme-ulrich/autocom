//! The app: wires the port, autobaud, renderer, log and the screen together.
//! Runs on the main thread; the port and the keyboard have their own threads.

mod busy;
mod find;
mod marks;
mod term;
mod tools;

use crate::ansi;
use crate::autobaud::{Action, Detector};
use crate::config::{self, BackspaceMode, ColorMode, Config, CrMode, EnterMode, HexMode, Marker, ScreenMode, TsMode};
use crate::keys;
use crate::log::Logger;
use crate::port::{LineSettings, PortCmd, PortEvent, PortHandle};
use crate::render::{Out, Renderer, Screen};
use crate::ui::raw::RawOut;
use crate::ui::picker::{PickResult, Picker};
use crate::ui::tui::{self, InputLine, MenuRow, StatusInfo};
use crate::AppEvent;
use crossbeam_channel::Receiver;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::{execute, terminal};
use ratatui::style::{Color, Modifier, Style};
use ratatui::Terminal;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MI {
    Help,
    Find,
    Info,
    Command,
    SecActions,
    AClear,
    AMark,
    AMarks,
    AWrite,
    ASendFile,
    AXmodem,
    ABreak,
    AReset,
    AReconnect,
    APaneRight,
    APaneDown,
    AWho,
    ASniff,
    ADetach,
    AQuit,
    SecPort,
    Port,
    Baud,
    Autobaud,
    Scan,
    Wide,
    Markers,
    Dtr,
    Rts,
    SecDisplay,
    Mode,
    Ts,
    TsFmt,
    Silence,
    SilenceThr,
    Hex,
    Color,
    RxCr,
    ShowOnly,
    Hide,
    Split,
    Wrap,
    Autoscroll,
    Timing,
    TimingGap,
    Title,
    DiskHistory,
    SecInput,
    Enter,
    Backspace,
    Echo,
    CharDelay,
    LineDelay,
    ResetLine,
    Mouse,
    Triggers,
    SecLog,
    Log,
    LogDir,
    LogRaw,
    SecShare,
    ShareTcp,
    SharePty,
    ShareWrite,
    ShareShow,
    SecProfile,
    Profile,
    Save,
    SaveAs,
    AskPort,
}

const MENU: &[MI] = &[
    MI::Help,
    MI::Find,
    MI::Info,
    MI::Command,
    MI::SecActions,
    MI::AClear,
    MI::AMark,
    MI::AMarks,
    MI::AWrite,
    MI::ASendFile,
    MI::AXmodem,
    MI::ABreak,
    MI::AReset,
    MI::AReconnect,
    MI::APaneRight,
    MI::APaneDown,
    MI::AWho,
    MI::ASniff,
    MI::ADetach,
    MI::AQuit,
    MI::SecPort,
    MI::Port,
    MI::Baud,
    MI::Autobaud,
    MI::Scan,
    MI::Wide,
    MI::Markers,
    MI::Dtr,
    MI::Rts,
    MI::SecDisplay,
    MI::Mode,
    MI::Ts,
    MI::TsFmt,
    MI::Silence,
    MI::SilenceThr,
    MI::Hex,
    MI::Color,
    MI::RxCr,
    MI::ShowOnly,
    MI::Hide,
    MI::Split,
    MI::Wrap,
    MI::Autoscroll,
    MI::Timing,
    MI::TimingGap,
    MI::Title,
    MI::DiskHistory,
    MI::SecInput,
    MI::Enter,
    MI::Backspace,
    MI::Echo,
    MI::CharDelay,
    MI::LineDelay,
    MI::ResetLine,
    MI::Mouse,
    MI::Triggers,
    MI::SecLog,
    MI::Log,
    MI::LogDir,
    MI::LogRaw,
    MI::SecShare,
    MI::ShareTcp,
    MI::SharePty,
    MI::ShareWrite,
    MI::ShareShow,
    MI::SecProfile,
    MI::Profile,
    MI::Save,
    MI::SaveAs,
    MI::AskPort,
];

impl MI {
    fn section(self) -> bool {
        matches!(self, MI::SecActions | MI::SecPort | MI::SecDisplay | MI::SecInput | MI::SecLog | MI::SecShare | MI::SecProfile)
    }
    fn label(self) -> &'static str {
        match self {
            MI::Help => "Help: keys, commands, tips",
            MI::Find => "Search the scrollback",
            MI::Info => "Session info and statistics",
            MI::Command => "Type a command",
            MI::SecActions => "Actions",
            MI::AClear => "Clear the screen",
            MI::AMark => "Bookmark the newest line",
            MI::AMarks => "Bookmarks: list and jump",
            MI::AWrite => "Save the scrollback to a file",
            MI::ASendFile => "Send a text file",
            MI::AXmodem => "Send a file with XMODEM",
            MI::ABreak => "Send BREAK",
            MI::AReset => "Reset the board (pulse)",
            MI::AReconnect => "Reconnect the port",
            MI::APaneRight => "Open another port beside (pane)",
            MI::APaneDown => "Open another port below (pane)",
            MI::AWho => "Who has the port open",
            MI::ASniff => "Sniff: watch the port another program has",
            MI::ADetach => "Detach: keep running in background",
            MI::AQuit => "Quit autocom",
            MI::SecPort => "Port",
            MI::Port => "Device",
            MI::Baud => "Baud",
            MI::Autobaud => "Autobaud",
            MI::Scan => "Scan list (board bauds)",
            MI::Wide => "Wide scan",
            MI::Markers => "Baud markers",
            MI::Dtr => "DTR",
            MI::Rts => "RTS",
            MI::SecDisplay => "Display",
            MI::Mode => "Screen mode",
            MI::Ts => "Timestamp",
            MI::TsFmt => "Timestamp format",
            MI::Silence => "Show silence",
            MI::SilenceThr => "Silence threshold (s)",
            MI::Hex => "Hex",
            MI::Color => "Colors",
            MI::RxCr => "Received CR",
            MI::ShowOnly => "Show only lines matching",
            MI::Hide => "Hide lines matching",
            MI::Split => "Split view: text | hex",
            MI::Wrap => "Wrap long lines",
            MI::Autoscroll => "Autoscroll (follow new data)",
            MI::Timing => "Timing: line length, pauses",
            MI::TimingGap => "Timing: show pauses from (ms)",
            MI::Title => "Window title: port and baud",
            MI::DiskHistory => "Keep all lines (history file)",
            MI::Mouse => "Mouse: wheel scrolls, drag copies",
            MI::SecInput => "Input",
            MI::Enter => "Enter sends",
            MI::Backspace => "Backspace sends",
            MI::Echo => "Local echo",
            MI::CharDelay => "Delay per character (ms)",
            MI::LineDelay => "Delay per line (ms)",
            MI::ResetLine => "Reset pulse (Ctrl-T R)",
            MI::Triggers => "Triggers",
            MI::SecLog => "Log",
            MI::Log => "Logging",
            MI::LogDir => "Log folder",
            MI::LogRaw => "Also raw bytes (.raw)",
            MI::SecShare => "Share with other programs",
            MI::ShareTcp => "TCP server",
            MI::SharePty => "Virtual serial port",
            MI::ShareWrite => "Others may send",
            MI::ShareShow => "Show what they send",
            MI::SecProfile => "Profile",
            MI::Profile => "Active profile (Enter: open)",
            MI::Save => "Save to active profile",
            MI::SaveAs => "Save as (name or path)",
            MI::AskPort => "Ask for port at start",
        }
    }
    fn action(self) -> bool {
        matches!(self, MI::AClear | MI::AMark | MI::AMarks | MI::AWrite | MI::ASendFile | MI::AXmodem | MI::ABreak | MI::AReset | MI::AReconnect | MI::APaneRight | MI::APaneDown | MI::AWho | MI::ASniff | MI::ADetach | MI::AQuit)
    }
    fn editable(self) -> bool {
        matches!(self, MI::Baud | MI::Scan | MI::TsFmt | MI::SilenceThr | MI::TimingGap | MI::LogDir | MI::SaveAs | MI::ShareTcp | MI::SharePty | MI::ShowOnly | MI::Hide | MI::CharDelay | MI::LineDelay)
    }
}

struct Menu {
    sel: usize,
    edit: Option<(String, usize)>,
    markers: Option<MarkerEditor>,
    msg: Option<String>,
}

struct MarkerEditor {
    sel: usize,
    edit: Option<(String, usize)>,
}

enum Overlay {
    Menu(Menu),
    Help,
    Picker(Picker),
    Profiles { sel: usize, items: Vec<PathBuf>, msg: Option<String> },
    /// All search matches, one per row
    FindList { sel: usize },
    /// Port, traffic and session details
    Info,
    /// One-line command prompt (Ctrl-T :)
    Prompt { input: InputLine },
    /// Bookmark list
    Marks { sel: usize },
    /// Who has the port open
    Busy(busy::Busy),
}

pub type Tui = Terminal<crate::ui::backend::QuietBackend>;

pub struct App {
    cfg: Config,
    profile_path: Option<PathBuf>,
    port: PortHandle,
    port_name: Option<String>,
    connected: bool,
    baud: u32,
    line: LineSettings,
    det: Detector,
    gen: u64,
    rend: Renderer,
    screen: Screen,
    logger: Logger,
    log_explicit: Option<PathBuf>,
    mode: ScreenMode,
    interactive: bool,
    raw: RawOut,
    /// `screen.pushed` when the alternate screen was entered.
    alt_from: u64,
    /// Created once at start (creating it queries the cursor, which must not race the keyboard thread).
    tui: Option<Tui>,
    alt_active: bool,
    tui_dirty: bool,
    last_draw: Instant,
    prefix: char,
    prefix_armed: bool,
    overlay: Option<Overlay>,
    input: InputLine,
    scroll: usize,
    last_pushed: u64,
    quit: bool,
    rx_bytes: u64,
    tx_bytes: u64,
    dtr: bool,
    rts: bool,
    status_msg: Option<(String, Instant)>,
    baud_memory: HashMap<String, Vec<u32>>,
    port_key: Option<String>,
    last_drop_note: Option<Instant>,
    help_scroll: usize,
    help_max: usize,
    bindings: Vec<(keys::BindKey, config::KeyBinding)>,
    events: crossbeam_channel::Sender<AppEvent>,
    /// Watching the port through USB monitoring instead of opening it
    sniffing: bool,
    share: crate::share::Share,
    last_share_drop: Option<Instant>,
    find: find::Find,
    find_open: bool,
    filter: crate::search::LineFilter,
    /// Raw mode with a filter: the unfinished line is drawn on the last row.
    raw_live: bool,
    raw_live_dirty: bool,
    triggers: crate::trigger::Engine,
    stats: tools::Stats,
    modem: Option<crate::port::ModemLines>,
    last_modem_query: Instant,
    transfer: Option<crate::transfer::Transfer>,
    replay: Option<tools::ReplayState>,
    port_info: Option<crate::port::PortInfo>,
    info_scroll: usize,
    marks: Vec<marks::Bookmark>,
    /// Looking at a bookmarked line (full-screen view until Esc)
    browse: Option<u64>,
    /// Autoscroll off since this line
    paused_from: Option<u64>,
    title_last: String,
    title_pushed: bool,
    mouse_on: bool,
    sel: Option<term::MouseSel>,
    /// The last frame drawn (mouse selections copy from it)
    frame: Option<ratatui::buffer::Buffer>,
    /// Bumped when the line filter changes
    filter_gen: u64,
    /// Filtered line count of the history file: (lines counted, filter_gen, shown)
    disk_vis: std::cell::Cell<(usize, u64, usize)>,
    /// Ctrl-T |: end here and go on as panes (true = new pane below)
    pane_request: Option<bool>,
}

/// What a window hands to the panes view when it splits itself.
pub struct PaneRequest {
    pub down: bool,
    pub cfg: Config,
    pub lines: Vec<String>,
}

impl App {
    pub fn new(cfg: Config, profile_path: Option<PathBuf>, port: PortHandle, log_explicit: Option<PathBuf>, tui: Option<Tui>, events: crossbeam_channel::Sender<AppEvent>) -> App {
        crate::theme::set(&cfg.theme);
        let interactive = tui.is_some();
        let mut display = cfg.display.clone();
        if !interactive {
            display.flush_ms = 0;
        }
        let rend = Renderer::new(display);
        let det = Detector::new(cfg.autobaud.clone(), cfg.baud);
        let prefix = keys::parse_prefix(&cfg.input.prefix).unwrap_or('t');
        let mut screen = Screen::new(cfg.display.scrollback);
        if cfg.display.disk_history && interactive {
            let _ = screen.set_disk_history(true);
        }
        let mode = if interactive { cfg.display.mode } else { ScreenMode::Raw };
        App {
            line: LineSettings::from_config(&cfg),
            baud: cfg.baud,
            profile_path,
            port,
            port_name: None,
            connected: false,
            det,
            gen: 0,
            rend,
            screen,
            logger: Logger::new(),
            log_explicit,
            mode,
            interactive,
            raw: RawOut::new(!interactive),
            alt_from: 0,
            tui,
            alt_active: false,
            tui_dirty: true,
            last_draw: Instant::now(),
            prefix,
            prefix_armed: false,
            overlay: None,
            input: InputLine::new(),
            scroll: 0,
            last_pushed: 0,
            quit: false,
            rx_bytes: 0,
            tx_bytes: 0,
            dtr: cfg.dtr,
            rts: cfg.rts,
            status_msg: None,
            baud_memory: load_baud_memory(),
            port_key: None,
            last_drop_note: None,
            help_scroll: 0,
            help_max: 0,
            bindings: compile_bindings(&cfg.keys),
            share: crate::share::Share::new(events.clone()),
            last_share_drop: None,
            find: find::Find::default(),
            find_open: false,
            filter: crate::search::LineFilter {
                show: crate::search::filter_regex(&cfg.display.show_only).ok().flatten(),
                hide: crate::search::filter_regex(&cfg.display.hide).ok().flatten(),
            },
            raw_live: false,
            raw_live_dirty: false,
            triggers: {
                let mut t = crate::trigger::Engine::new(&cfg.triggers);
                t.enabled = cfg.triggers_enabled;
                t
            },
            stats: tools::Stats::new(),
            modem: None,
            last_modem_query: Instant::now(),
            transfer: None,
            replay: None,
            port_info: None,
            info_scroll: 0,
            marks: Vec::new(),
            browse: None,
            paused_from: None,
            title_last: String::new(),
            title_pushed: false,
            mouse_on: false,
            sel: None,
            frame: None,
            filter_gen: 0,
            disk_vis: std::cell::Cell::new((0, u64::MAX, 0)),
            pane_request: None,
            events,
            sniffing: false,
            cfg,
        }
    }

    fn alt_screen(&self) -> bool {
        self.mode == ScreenMode::Tui || self.overlay.is_some() || self.find_open || self.rend.cfg.split || self.browse.is_some()
    }

    /// Replay mode: the "port" is a recorded file.
    pub fn set_replay(&mut self, speed: f64) {
        self.replay = Some(tools::ReplayState { done: 0, total: 0, paused: false, speed });
        self.det.set_enabled(false);
    }

    // ---------- output ----------

    fn emit(&mut self, outs: Vec<Out>) {
        if outs.is_empty() {
            return;
        }
        let mut done = Vec::new();
        let alt = self.alt_screen();
        let paused = self.paused_from.is_some();
        let filtered = !alt && !paused && self.filter.active() && self.interactive;
        for o in &outs {
            let from = done.len();
            self.screen.apply(o, &mut done);
            if filtered {
                let d: Vec<String> = done[from..].to_vec();
                self.raw_filtered(o, &d);
            }
        }
        for l in &done {
            self.logger.line(l);
        }
        if alt {
            self.tui_dirty = true;
        } else if paused {
            // Autoscroll off: hold the output; it is printed when autoscroll comes back.
        } else if filtered {
            if std::mem::take(&mut self.raw_live_dirty) {
                self.raw_redraw_live();
            }
        } else {
            for o in &outs {
                self.raw.apply(o);
            }
        }
    }

    fn note(&mut self, text: &str) {
        self.note_styled(text, &crate::theme::get().notice);
    }

    fn note_styled(&mut self, text: &str, style: &str) {
        let text = &cap(text);
        let mut out = Vec::new();
        self.rend.info(Instant::now(), &format!("[autocom] {text}"), style, &mut out);
        self.emit(out);
        self.status_msg = Some((text.to_string(), Instant::now()));
    }

    fn flash(&mut self, text: &str) {
        let text = &cap(text);
        // Short feedback: a status message in TUI/menus, a note line in raw mode.
        if self.alt_screen() {
            self.status_msg = Some((text.to_string(), Instant::now()));
            self.tui_dirty = true;
        } else {
            self.note(text);
        }
    }

    // ---------- terminal modes ----------

    fn enter_alt(&mut self) {
        if self.alt_active || self.tui.is_none() {
            return;
        }
        self.raw.flush();
        let _ = execute!(std::io::stdout(), terminal::EnterAlternateScreen);
        if let Some(t) = self.tui.as_mut() {
            let _ = t.autoresize();
            let _ = t.clear();
        }
        self.alt_active = true;
        self.sync_mouse();
        // The partial line (if any) is printed again on return; drop it from the raw view now.
        self.alt_from = self.screen.pushed;
        if !self.screen.cur.is_empty() {
            self.raw.write_bytes(b"\r\x1b[2K");
            self.raw.flush();
        }
        self.tui_dirty = true;
    }

    fn leave_alt(&mut self) {
        if !self.alt_active {
            return;
        }
        self.alt_active = false;
        self.sync_mouse();
        if let Some(t) = self.tui.as_mut() {
            let _ = t.show_cursor();
        }
        let _ = execute!(std::io::stdout(), terminal::LeaveAlternateScreen);
        // Print what arrived while the full-screen view was up, so the terminal history stays complete.
        if self.paused_from.is_none() {
            let from = self.alt_from;
            self.reprint_since(from);
        }
    }

    /// Print lines pushed since `from` (and the unfinished line) to the normal screen.
    fn reprint_since(&mut self, from: u64) {
        let n = self.screen.len();
        let new = (self.screen.pushed.saturating_sub(from) as usize).min(n);
        let start = n - new.min(2000);
        let lines: Vec<String> = (start..n).filter(|&i| !self.filter.active() || self.filter.pass(&self.screen.plain_at(i))).map(|i| self.screen.line_at(i).into_owned()).collect();
        if self.filter.active() && self.interactive {
            self.raw.print_lines(&lines, "");
            self.raw_live = false;
            self.raw_redraw_live();
        } else {
            self.raw.print_lines(&lines, &self.screen.cur.clone());
        }
        self.raw.flush();
    }

    fn sync_screen_mode(&mut self) {
        if self.alt_screen() {
            self.enter_alt();
        } else if self.alt_active {
            self.leave_alt();
        }
    }

    fn set_mode(&mut self, m: ScreenMode) {
        if m == self.mode {
            return;
        }
        self.mode = m;
        self.rend.cfg.mode = m;
        self.sync_screen_mode();
        if m == ScreenMode::Raw && self.overlay.is_none() {
            self.note("raw mode: keys go straight to the port (Ctrl-T i for the input line)");
        }
    }

    fn open_overlay(&mut self, o: Overlay) {
        self.overlay = Some(o);
        self.sync_screen_mode();
        self.tui_dirty = true;
    }

    fn close_overlay(&mut self) {
        self.overlay = None;
        self.sync_screen_mode();
        self.tui_dirty = true;
    }

    // ---------- main loop ----------

    pub fn run(&mut self, rx: Receiver<AppEvent>) {
        // Saved DTR/RTS (the port opens with both on)
        if !self.dtr {
            self.port.send(PortCmd::Dtr(false));
        }
        if !self.rts {
            self.port.send(PortCmd::Rts(false));
        }
        if self.cfg.log.enabled || self.log_explicit.is_some() {
            self.start_log();
        }
        let pre = self.prefix.to_ascii_uppercase();
        if self.interactive {
            let th = crate::theme::get();
            let r = crate::ansi::RESET;
            let banner = if self.rend.cfg.color == ColorMode::Off {
                format!("autocom {} | Ctrl-{pre} m Menu, Ctrl-{pre} ? Help, Ctrl-{pre} q Quit", env!("CARGO_PKG_VERSION"))
            } else {
                format!("{}autocom {}{r}{} | Ctrl-{pre} m Menu, Ctrl-{pre} ? Help, Ctrl-{pre} q Quit", th.banner, env!("CARGO_PKG_VERSION"), th.notice)
            };
            self.note(&banner);
        }
        let sc = self.cfg.share.clone();
        self.apply_share(&crate::config::ShareCfg::default(), &sc);
        self.sync_screen_mode();
        let mut last_tick = Instant::now();
        while !self.quit {
            if crate::STOP.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let wait = if self.rend.needs_tick() || self.det.is_scanning() { Duration::from_millis(4) } else { Duration::from_millis(40) };
            match rx.recv_timeout(wait) {
                Ok(ev) => {
                    self.handle(ev);
                    // Drain what is queued so output is written in bigger pieces.
                    let mut n = 0;
                    while n < 256 {
                        match rx.try_recv() {
                            Ok(ev) => self.handle(ev),
                            Err(_) => break,
                        }
                        n += 1;
                        if self.quit {
                            break;
                        }
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }
            let now = Instant::now();
            if now.duration_since(last_tick) >= Duration::from_millis(2) {
                last_tick = now;
                let mut out = Vec::new();
                self.rend.tick(now, &mut out);
                self.emit(out);
                if let Some(a) = self.det.tick(now) {
                    self.autobaud_action(a);
                }
                self.logger.tick();
                self.stats.sample(self.rx_bytes, self.tx_bytes);
                if matches!(self.overlay, Some(Overlay::Info)) && now.duration_since(self.last_modem_query) >= Duration::from_millis(500) {
                    self.last_modem_query = now;
                    if self.connected && self.replay.is_none() {
                        self.port.send(PortCmd::QueryModem);
                    }
                    self.tui_dirty = true;
                }
                if (self.transfer.is_some() || self.replay.is_some()) && self.mode == ScreenMode::Tui {
                    self.tui_dirty |= now.duration_since(self.last_draw) > Duration::from_millis(500);
                }
                if let Some(Overlay::Picker(p)) = self.overlay.as_mut() {
                    if p.tick() {
                        self.tui_dirty = true;
                    }
                }
            }
            if let Some((_, t)) = &self.status_msg {
                if t.elapsed() > Duration::from_secs(4) {
                    self.status_msg = None;
                    self.tui_dirty = true;
                }
            }
            self.update_title();
            self.raw.flush();
            if self.alt_active && self.tui_dirty && self.last_draw.elapsed() >= Duration::from_millis(16) {
                self.draw();
            }
        }
        let mut out = Vec::new();
        self.rend.finish(&mut out);
        self.emit(out);
        if self.alt_active {
            self.overlay = None;
            self.mode = ScreenMode::Raw;
            self.leave_alt();
        }
        self.restore_title();
        self.raw.flush();
        self.logger.stop();
        self.share.stop_all();
        self.port.send(PortCmd::Quit);
    }

    fn handle(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::Port(p) => self.port_event(p),
            AppEvent::Term(Event::Key(k)) => {
                if k.kind != KeyEventKind::Release {
                    if self.sel.take().is_some() {
                        self.tui_dirty = true;
                    }
                    self.key(k);
                }
            }
            AppEvent::Term(Event::Paste(s)) => self.paste(&s),
            AppEvent::Term(Event::Resize(c, _)) => {
                self.raw.cols = c as usize;
                self.tui_dirty = true;
                // Only in the full-screen view: resizing clears the screen, which must not
                // wipe the normal screen's text.
                if self.alt_active {
                    if let Some(t) = self.tui.as_mut() {
                        let _ = t.autoresize();
                    }
                }
            }
            AppEvent::Term(Event::Mouse(m)) => self.mouse_event(m),
            AppEvent::Term(_) => {}
            AppEvent::InputClosed => {}
            AppEvent::Shell(line, err) => {
                if err {
                    self.note_styled(&format!("| {line}"), &crate::theme::get().error);
                } else {
                    self.note(&format!("| {line}"));
                }
            }
            AppEvent::Share(e) => self.share_event(e),
            AppEvent::Transfer(e) => self.transfer_event(e),
            AppEvent::TriggerDue(i) => self.trigger_action(i),
        }
    }

    // ---------- sharing ----------

    /// Start or stop the TCP server and the virtual port where `new` differs from `old`.
    fn apply_share(&mut self, old: &crate::config::ShareCfg, new: &crate::config::ShareCfg) {
        let first = !self.share.active() && old == &crate::config::ShareCfg::default();
        if new.tcp != old.tcp || (first && !new.tcp.is_empty()) {
            if new.tcp.trim().is_empty() {
                if self.share.tcp_label().is_some() {
                    self.share.stop_tcp();
                    self.note("TCP sharing off");
                }
            } else {
                match self.share.start_tcp(&new.tcp) {
                    Ok(a) => self.note(&format!("Sharing over TCP on {a} (connect with: nc {} {})", a.rsplit_once(':').map(|x| x.0).unwrap_or(&a).replace("0.0.0.0", "<this-host>"), a.rsplit_once(':').map(|x| x.1).unwrap_or(""))),
                    Err(e) => self.note_styled(&format!("TCP sharing not started: {e}"), &crate::theme::get().error),
                }
            }
        }
        if new.pty != old.pty || (first && !new.pty.is_empty()) {
            if new.pty.trim().is_empty() {
                if self.share.pty_label().is_some() {
                    self.share.stop_pty();
                    self.note("Virtual port removed");
                }
            } else {
                match self.share.start_pty(&new.pty) {
                    Ok(l) => self.note(&format!("Virtual port {l}: other programs can open it like a serial port")),
                    Err(e) => self.note_styled(&format!("Virtual port not created: {e}"), &crate::theme::get().error),
                }
            }
        }
        self.tui_dirty = true;
    }

    fn set_share(&mut self, f: impl FnOnce(&mut crate::config::ShareCfg)) {
        let old = self.cfg.share.clone();
        let mut new = old.clone();
        f(&mut new);
        self.cfg.share = new.clone();
        self.apply_share(&old, &new);
    }

    fn share_event(&mut self, e: crate::share::ShareEvent) {
        use crate::share::ShareEvent as E;
        match e {
            E::Connected { who } => self.note(&format!("{who} connected ({} client(s))", self.share.clients())),
            E::Disconnected { who } => self.note(&format!("{who} disconnected")),
            E::Error(m) => self.note_styled(&m, &crate::theme::get().error),
            E::Data { who, data } => {
                if !self.cfg.share.allow_write || !self.connected {
                    if self.last_share_drop.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                        self.last_share_drop = Some(Instant::now());
                        let why = if self.connected { "sharing is read-only" } else { "not connected" };
                        self.flash(&format!("Data from {who} not sent: {why}"));
                    }
                    return;
                }
                if self.cfg.share.show_tx {
                    let mut out = Vec::new();
                    self.rend.feed(Instant::now(), &data, true, &mut out);
                    self.emit(out);
                }
                self.tx_bytes += data.len() as u64;
                let _ = self.port.lo.send(data);
            }
        }
    }

    fn port_event(&mut self, p: PortEvent) {
        match p {
            PortEvent::Rx { t, gen, data } => {
                self.rx_bytes += data.len() as u64;
                self.logger.raw(&data, t);
                if let Some(last) = self.stats.last_rx {
                    self.stats.longest_gap = self.stats.longest_gap.max(t.saturating_duration_since(last));
                }
                self.stats.last_rx = Some(t);
                self.stats.count_suspect(&data);
                // During an XMODEM transfer the device's answers belong to the transfer.
                if let Some(tap) = self.transfer.as_ref().and_then(|x| x.tap.as_ref()) {
                    let _ = tap.send(data);
                    return;
                }
                self.share.broadcast(&data);
                self.run_triggers(&data, t);
                let mut out = Vec::new();
                self.rend.feed(t, &data, false, &mut out);
                self.emit(out);
                if gen == self.gen && !self.sniffing {
                    if let Some(a) = self.det.feed(&data, t) {
                        self.autobaud_action(a);
                    }
                }
                self.tui_dirty = true;
            }
            PortEvent::BaudApplied { baud, gen } if self.sniffing => {
                self.gen = gen;
                if baud != self.baud {
                    self.baud = baud;
                    self.note(&format!("the program that has the port set {baud} baud"));
                }
            }
            PortEvent::BaudApplied { baud, gen } => {
                self.gen = gen;
                self.baud = baud;
                self.det.applied(baud);
                self.tui_dirty = true;
            }
            PortEvent::Opened { name, baud, gen } => {
                self.connected = true;
                self.gen = gen;
                self.baud = baud;
                let key = name.clone();
                if let Some(h) = self.baud_memory.get(&key) {
                    for b in h.iter().rev() {
                        if !self.det.history.contains(b) {
                            self.det.history.insert(0, *b);
                        }
                    }
                }
                self.port_key = Some(key);
                if self.stats.opened_at.is_some() {
                    self.stats.reconnects += 1;
                }
                self.stats.opened_at = Some(Instant::now());
                self.port_info = crate::port::list_ports().into_iter().find(|p| p.name == name || p.by_id.as_deref() == Some(name.as_str()));
                self.modem = None;
                if matches!(self.overlay, Some(Overlay::Busy(_))) {
                    self.close_overlay();
                }
                if self.sniffing {
                    self.note(&format!("sniffing {}: what the device sends as usual, what the program that has the port sends as » lines. Read only; :sniff off to stop", name.trim_end_matches(" (sniff)")));
                } else {
                    self.note(&format!("connected {name} {baud} {}", self.line.short()));
                }
                self.port_name = Some(name);
            }
            PortEvent::Closed { reason } => {
                self.connected = false;
                if self.replay.is_some() {
                    if !self.interactive {
                        self.quit = true;
                        return;
                    }
                    self.note(&format!("{reason} (Ctrl-T / to search, Ctrl-T q to quit)"));
                } else if self.sniffing {
                    self.note_styled(&format!("sniffing ended: {reason}"), &crate::theme::get().error);
                } else {
                    self.note_styled(&format!("disconnected: {reason}; waiting for the port to come back"), &crate::theme::get().error);
                }
            }
            PortEvent::Error(e) => {
                self.stats.errors += 1;
                self.stats.last_error = e.clone();
                self.note_styled(&e, &crate::theme::get().error);
            }
            PortEvent::Modem(m) => self.modem_update(m),
            PortEvent::Sniffed { t, data } => self.sniffed(t, &data),
            PortEvent::Busy { path, holders } => self.port_busy(path, holders),
            PortEvent::ReplayPos { done, total, paused } => {
                if let Some(r) = self.replay.as_mut() {
                    r.done = done;
                    r.total = total;
                    r.paused = paused;
                }
                self.tui_dirty = true;
            }
        }
    }

    fn autobaud_action(&mut self, a: Action) {
        match a {
            Action::Switch { baud, reason, lock } => {
                self.port.send(PortCmd::SetBaud(baud));
                if lock {
                    self.autobaud_line(baud, &reason);
                    self.remember_baud(baud);
                } else {
                    self.status_msg = Some((format!("autobaud: trying {baud} ({reason})"), Instant::now()));
                    self.tui_dirty = true;
                }
            }
            Action::Locked { baud, reason } => {
                self.autobaud_line(baud, &reason);
                self.remember_baud(baud);
            }
        }
    }

    fn autobaud_line(&mut self, baud: u32, reason: &str) {
        let head = format!("[AUTOBAUD: {baud}] ");
        let dashes = "-".repeat(60usize.saturating_sub(head.len()));
        let mut out = Vec::new();
        self.rend.info(Instant::now(), &format!("{head}{dashes} {reason}"), &crate::theme::get().autobaud, &mut out);
        self.emit(out);
    }

    fn remember_baud(&mut self, baud: u32) {
        let Some(k) = self.port_key.clone() else { return };
        let v = self.baud_memory.entry(k).or_default();
        if v.first() == Some(&baud) {
            return;
        }
        v.retain(|b| *b != baud);
        v.insert(0, baud);
        v.truncate(6);
        save_baud_memory(&self.baud_memory);
    }

    fn send(&mut self, data: Vec<u8>) {
        if data.is_empty() {
            return;
        }
        if self.sniffing {
            if self.last_drop_note.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                self.last_drop_note = Some(Instant::now());
                self.flash("Sniffing is read only: what you type is not sent (:sniff off to open the port)");
            }
            return;
        }
        if !self.connected {
            // Say it once in a while, not on every key.
            if self.last_drop_note.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                self.last_drop_note = Some(Instant::now());
                self.flash("Not connected: what you type is not sent (Ctrl-T o to choose a port)");
            }
            return;
        }
        if self.cfg.input.local_echo {
            let mut out = Vec::new();
            self.rend.feed(Instant::now(), &data, true, &mut out);
            self.emit(out);
        }
        self.tx_bytes += data.len() as u64;
        self.port.send(PortCmd::Tx(data));
    }

    fn set_baud_manual(&mut self, b: u32) {
        self.det.manual(b);
        self.port.send(PortCmd::SetBaud(b));
        self.baud = b;
        self.autobaud_line(b, "manual");
    }

    fn baud_steps(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.det.cfg.scan.clone();
        v.extend_from_slice(config::WIDE_SCAN);
        v.sort_unstable();
        v.dedup();
        v
    }

    fn step_baud(&mut self, dir: i32) {
        let v = self.baud_steps();
        let next = if dir > 0 { v.iter().find(|b| **b > self.baud).or(v.first()) } else { v.iter().rev().find(|b| **b < self.baud).or(v.last()) };
        if let Some(&b) = next {
            self.set_baud_manual(b);
        }
    }

    fn start_log(&mut self) {
        let explicit = self.log_explicit.clone();
        match self.logger.start(&self.cfg.log, explicit.as_deref()) {
            Ok(p) => {
                self.cfg.log.enabled = true;
                // Put the recent screen into the log first, so it starts with context.
                self.note(&format!("log on: {}", p.display()));
            }
            Err(e) => self.note_styled(&format!("log: {e:#}"), &crate::theme::get().error),
        }
    }

    fn toggle_log(&mut self) {
        if self.logger.active() {
            let p = self.logger.path.clone();
            self.note(&format!("log off: {}", p.map(|p| p.display().to_string()).unwrap_or_default()));
            self.logger.stop();
            self.cfg.log.enabled = false;
            self.log_explicit = None;
        } else {
            self.start_log();
        }
    }

    fn set_hex(&mut self, m: HexMode) {
        let mut out = Vec::new();
        self.rend.set_hex(m, &mut out);
        self.emit(out);
    }

    fn cycle<T: Copy + PartialEq>(all: &[T], cur: T, dir: i32) -> T {
        let i = all.iter().position(|x| *x == cur).unwrap_or(0) as i32;
        let n = all.len() as i32;
        all[((i + dir).rem_euclid(n)) as usize]
    }

    // ---------- keys ----------

    fn key(&mut self, k: KeyEvent) {
        if self.prefix_armed {
            self.prefix_armed = false;
            self.tui_dirty = true;
            if let KeyCode::Char(c) = k.code {
                if let Some(b) = self.bindings.iter().find(|(bk, _)| *bk == keys::BindKey::Prefix(c)).map(|(_, b)| b.clone()) {
                    self.run_binding(&b);
                    return;
                }
            }
            self.command(k);
            return;
        }
        if self.overlay.is_none() && !self.find_open {
            if let Some(b) = self.bindings.iter().find(|(bk, _)| keys::matches(bk, &k)).map(|(_, b)| b.clone()) {
                self.run_binding(&b);
                return;
            }
        }
        if keys::is_ctrl(&k, self.prefix) {
            self.prefix_armed = true;
            self.tui_dirty = true;
            return;
        }
        if self.overlay.is_some() {
            self.overlay_key(k);
            return;
        }
        if self.find_open {
            if k.code == KeyCode::Char('m') && k.modifiers.contains(KeyModifiers::ALT) {
                self.mark_toggle("");
                return;
            }
            self.find_key(k);
            return;
        }
        if self.browse.is_some() {
            self.browse_key(k);
            return;
        }
        match self.mode {
            ScreenMode::Raw => {
                // Split view in raw mode: Shift+PgUp/PgDn/Up/Down scroll, everything else goes to the port.
                if self.rend.cfg.split && k.modifiers.contains(KeyModifiers::SHIFT) {
                    match k.code {
                        KeyCode::PageUp => return self.scroll_by(self.page() as i64),
                        KeyCode::PageDown => return self.scroll_by(-(self.page() as i64)),
                        KeyCode::Up => return self.scroll_by(1),
                        KeyCode::Down => return self.scroll_by(-1),
                        KeyCode::End => {
                            self.scroll = 0;
                            self.tui_dirty = true;
                            return;
                        }
                        _ => {}
                    }
                }
                let b = keys::key_bytes(&k, self.cfg.input.enter, self.cfg.input.backspace);
                self.send(b);
            }
            ScreenMode::Tui => self.tui_key(k),
        }
    }

    fn run_binding(&mut self, b: &config::KeyBinding) {
        self.run_action(&b.key, &b.send, &b.command, &b.shell);
    }

    /// Send text, run an autocom command, or run a program (whichever is given).
    fn run_action(&mut self, label: &str, send: &str, command: &str, shell: &str) {
        if !send.is_empty() {
            self.send(keys::unescape(send));
        } else if !command.is_empty() {
            let c = command.trim().trim_start_matches(':').to_string();
            self.colon_command(&c);
        } else if !shell.is_empty() {
            self.note(&format!("{label}: running {shell}"));
            let cmd = shell.to_string();
            let tx = self.events.clone();
            std::thread::spawn(move || {
                #[cfg(windows)]
                let out = std::process::Command::new("cmd").args(["/C", &cmd]).output();
                #[cfg(not(windows))]
                let out = std::process::Command::new("sh").args(["-c", &cmd]).output();
                match out {
                    Ok(o) => {
                        for l in String::from_utf8_lossy(&o.stdout).lines() {
                            let _ = tx.send(AppEvent::Shell(l.to_string(), false));
                        }
                        for l in String::from_utf8_lossy(&o.stderr).lines() {
                            let _ = tx.send(AppEvent::Shell(l.to_string(), true));
                        }
                        let code = o.status.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
                        let _ = tx.send(AppEvent::Shell(format!("Done: {cmd} (exit {code})"), !o.status.success()));
                    }
                    Err(e) => {
                        let _ = tx.send(AppEvent::Shell(format!("Could not run {cmd}: {e}"), true));
                    }
                }
            });
        }
    }

    fn paste(&mut self, s: &str) {
        if let Some(Overlay::Menu(m)) = self.overlay.as_mut() {
            let ed = match m.markers.as_mut() {
                Some(me) => me.edit.as_mut(),
                None => m.edit.as_mut(),
            };
            if let Some((buf, cur)) = ed {
                let mut chars: Vec<char> = buf.chars().collect();
                for c in s.chars().filter(|c| !c.is_control()) {
                    chars.insert(*cur, c);
                    *cur += 1;
                }
                *buf = chars.into_iter().collect();
                self.tui_dirty = true;
            }
            return;
        }
        match self.mode {
            ScreenMode::Raw => {
                if self.paste_slow(s) {
                    return;
                }
                // Pasted newlines become the Enter sequence.
                let text = s.replace("\r\n", "\n");
                let mut v = Vec::new();
                for c in text.chars() {
                    if c == '\n' {
                        v.extend_from_slice(self.cfg.input.enter.bytes());
                    } else {
                        let mut b = [0u8; 4];
                        v.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
                    }
                }
                self.send(v);
            }
            ScreenMode::Tui => {
                let text = s.replace("\r\n", "\n");
                let mut lines = text.split('\n').peekable();
                while let Some(l) = lines.next() {
                    for c in l.chars() {
                        self.input.insert(c);
                    }
                    if lines.peek().is_some() {
                        self.submit_input();
                    }
                }
                self.tui_dirty = true;
            }
        }
    }

    fn command(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let c = match k.code {
            KeyCode::Char(c) => c,
            KeyCode::Esc => return,
            _ => return,
        };
        if ctrl && c.to_ascii_lowercase() == self.prefix {
            // Prefix twice sends the prefix byte itself.
            self.send(vec![self.prefix as u8 - b'a' + 1]);
            return;
        }
        if ctrl {
            match c.to_ascii_lowercase() {
                'x' | 'q' => self.quit = true,
                'l' => self.clear_screen(),
                'h' => self.open_overlay(Overlay::Help),
                _ => {}
            }
            return;
        }
        match c {
            'q' | 'x' => self.quit = true,
            'm' => self.open_overlay(Overlay::Menu(Menu { sel: 0, edit: None, markers: None, msg: None })),
            '?' => self.open_overlay(Overlay::Help),
            'o' => {
                let p = self.new_picker();
                self.open_overlay(Overlay::Picker(p));
            }
            'a' => {
                let on = !self.det.cfg.enabled;
                self.det.set_enabled(on);
                self.det.current = self.baud;
                let msg = if on { "autobaud on".to_string() } else { format!("autobaud off, baud stays {}", self.baud) };
                self.flash(&msg);
            }
            '+' | '=' => self.step_baud(1),
            '-' | '_' => self.step_baud(-1),
            't' => {
                let m = Self::cycle(&TsMode::ALL, self.rend.cfg.timestamp, 1);
                self.rend.cfg.timestamp = m;
                self.flash(&format!("timestamp {}", m.name()));
            }
            's' => {
                self.rend.cfg.silence = !self.rend.cfg.silence;
                let on = self.rend.cfg.silence;
                self.flash(&format!("silence lines {} (threshold {} s)", if on { "on" } else { "off" }, self.rend.cfg.silence_threshold));
            }
            'h' => {
                let m = Self::cycle(&HexMode::ALL, self.rend.cfg.hex, 1);
                self.set_hex(m);
                self.flash(&format!("hex {}", m.name()));
            }
            'c' => {
                let m = Self::cycle(&ColorMode::ALL, self.rend.cfg.color, 1);
                self.rend.cfg.color = m;
                self.flash(&format!("colors {}", m.name()));
            }
            'l' => self.toggle_log(),
            'i' => {
                let m = if self.mode == ScreenMode::Raw { ScreenMode::Tui } else { ScreenMode::Raw };
                self.set_mode(m);
            }
            'e' => {
                self.cfg.input.local_echo = !self.cfg.input.local_echo;
                self.flash(&format!("local echo {}", if self.cfg.input.local_echo { "on" } else { "off" }));
            }
            'n' => {
                self.cfg.input.enter = Self::cycle(&EnterMode::ALL, self.cfg.input.enter, 1);
                self.flash(&format!("Enter sends {}", self.cfg.input.enter.name()));
            }
            'd' => {
                self.dtr = !self.dtr;
                self.port.send(PortCmd::Dtr(self.dtr));
                self.flash(&format!("DTR {}", if self.dtr { "on" } else { "off" }));
            }
            'r' => {
                self.rts = !self.rts;
                self.port.send(PortCmd::Rts(self.rts));
                self.flash(&format!("RTS {}", if self.rts { "on" } else { "off" }));
            }
            'b' => {
                self.port.send(PortCmd::Break(Duration::from_millis(250)));
                self.flash("BREAK sent (250 ms)");
            }
            'k' => self.clear_screen(),
            'S' | 'I' => {
                self.last_modem_query = Instant::now() - Duration::from_secs(1);
                self.open_overlay(Overlay::Info);
            }
            '/' => self.find_open(),
            ':' => self.open_prompt(""),
            'f' => {
                if self.transfer.is_some() {
                    self.cancel_transfer();
                } else {
                    self.open_prompt("sendfile ");
                }
            }
            'X' => {
                if self.transfer.is_some() {
                    self.cancel_transfer();
                } else {
                    self.open_prompt("xmodem ");
                }
            }
            'F' => self.open_prompt("filter "),
            'w' => self.open_prompt("write "),
            'R' => self.reset_pulse(None),
            'v' => self.toggle_split(),
            'M' => self.mark_toggle(""),
            ']' => self.mark_jump(1),
            '[' => self.mark_jump(-1),
            'B' => self.marks_list_open(),
            ' ' => self.toggle_autoscroll(),
            'W' => {
                self.rend.cfg.wrap = !self.rend.cfg.wrap;
                self.tui_dirty = true;
                self.flash(&format!("wrap long lines {} (full-screen view)", if self.rend.cfg.wrap { "on" } else { "off" }));
            }
            'p' => self.replay_command("pause", ""),
            'T' => self.toggle_timing(),
            'D' => self.detach(),
            '|' | '\\' => self.open_pane(false),
            '"' => self.open_pane(true),
            _ => self.flash(&format!("unknown command key '{c}' (Ctrl-{} ? for help)", self.prefix.to_ascii_uppercase())),
        }
    }

    fn menu_action(&mut self, it: MI) {
        match it {
            MI::AClear => self.clear_screen(),
            MI::AMark => self.mark_toggle(""),
            MI::AMarks => self.marks_list_open(),
            MI::AWrite => self.open_prompt("write "),
            MI::ASendFile => self.open_prompt("sendfile "),
            MI::AXmodem => self.open_prompt("xmodem "),
            MI::ABreak => {
                self.port.send(PortCmd::Break(Duration::from_millis(250)));
                self.flash("BREAK sent (250 ms)");
            }
            MI::AReset => self.reset_pulse(None),
            MI::AReconnect => self.colon_command("reconnect"),
            MI::APaneRight => self.open_pane(false),
            MI::APaneDown => self.open_pane(true),
            MI::AWho => self.who(""),
            MI::ASniff => {
                if self.sniffing {
                    self.stop_sniff();
                } else {
                    self.start_sniff("");
                }
            }
            MI::ADetach => self.detach(),
            MI::AQuit => self.quit = true,
            _ => {}
        }
    }

    fn toggle_split(&mut self) {
        self.rend.cfg.split = !self.rend.cfg.split;
        self.scroll = 0;
        self.sync_screen_mode();
        self.tui_dirty = true;
        if self.rend.cfg.split {
            let tip = if self.mode == ScreenMode::Raw { "keys still go to the board; Shift+PgUp/PgDn scroll" } else { "PgUp/PgDn scroll both sides together" };
            self.flash(&format!("split view on: text left, hex right ({tip}; Ctrl-T v to close)"));
        } else {
            self.flash("split view off");
        }
    }

    fn clear_screen(&mut self) {
        self.screen.clear();
        if !self.alt_screen() && self.interactive {
            self.raw.write_bytes(b"\x1b[2J\x1b[H");
        }
        self.tui_dirty = true;
    }

    fn tui_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        self.tui_dirty = true;
        match k.code {
            KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
                'c' => self.send(vec![3]),
                'd' => self.send(vec![4]),
                'z' => self.send(vec![0x1a]),
                'u' => {
                    self.input.buf.drain(..self.input.cursor);
                    self.input.cursor = 0;
                }
                'k' => {
                    let c = self.input.cursor;
                    self.input.buf.truncate(c);
                }
                'w' => self.input.delete_word(),
                'a' => self.input.cursor = 0,
                'e' => self.input.cursor = self.input.buf.len(),
                'l' => self.clear_screen(),
                'f' => self.find_open(),
                _ => {}
            },
            KeyCode::Char(c) => self.input.insert(c),
            KeyCode::Enter => self.submit_input(),
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Delete => self.input.delete(),
            KeyCode::Left => self.input.cursor = self.input.cursor.saturating_sub(1),
            KeyCode::Right => self.input.cursor = (self.input.cursor + 1).min(self.input.buf.len()),
            KeyCode::Home => self.input.cursor = 0,
            KeyCode::End => self.input.cursor = self.input.buf.len(),
            KeyCode::Up if shift => self.scroll_by(1),
            KeyCode::Down if shift => self.scroll_by(-1),
            KeyCode::Up => self.input.up(),
            KeyCode::Down => self.input.down(),
            KeyCode::PageUp => {
                let h = self.page();
                self.scroll_by(h as i64);
            }
            KeyCode::PageDown => {
                let h = self.page();
                self.scroll_by(-(h as i64));
            }
            KeyCode::Esc => self.scroll = 0,
            KeyCode::Tab => self.send(vec![b'\t']),
            _ => {}
        }
    }

    fn page(&self) -> usize {
        let p = terminal::size().map(|(_, h)| h as usize).unwrap_or(24).saturating_sub(4).max(1);
        // In split view a line takes several rows (its hex), so a page holds fewer lines.
        if self.rend.cfg.split {
            (p / 3).max(1)
        } else {
            p
        }
    }

    fn scroll_by(&mut self, d: i64) {
        let max = self.visible_total().saturating_sub(1);
        let s = (self.scroll as i64 + d).clamp(0, max as i64);
        self.scroll = s as usize;
        self.tui_dirty = true;
    }

    fn submit_input(&mut self) {
        let text = self.input.text();
        self.input.push_history(&text, self.cfg.input.history);
        self.input.set("");
        self.scroll = 0;
        if let Some(cmd) = text.strip_prefix(':') {
            if !cmd.starts_with(':') {
                self.colon_command(cmd.trim());
                return;
            }
        }
        let line = text.strip_prefix(':').filter(|r| r.starts_with(':')).unwrap_or(&text).to_string();
        let mut data = line.into_bytes();
        data.extend_from_slice(self.cfg.input.enter.bytes());
        self.send(data);
    }

    fn colon_command(&mut self, cmd: &str) {
        let mut it = cmd.split_whitespace();
        let name = it.next().unwrap_or("");
        let arg = it.collect::<Vec<_>>().join(" ");
        let on_off = |s: &str, cur: bool| match s {
            "on" | "1" | "yes" => true,
            "off" | "0" | "no" => false,
            _ => !cur,
        };
        match name {
            "q" | "quit" | "exit" => self.quit = true,
            "baud" | "b" => match arg.parse::<u32>() {
                Ok(b) if b > 0 => self.set_baud_manual(b),
                _ => self.flash("usage: :baud 460800"),
            },
            "auto" | "autobaud" => {
                let on = on_off(&arg, self.det.cfg.enabled);
                self.det.set_enabled(on);
                self.det.current = self.baud;
                self.flash(&format!("autobaud {}", if on { "on" } else { "off" }));
            }
            "ts" | "timestamp" => {
                let m = TsMode::ALL.iter().copied().find(|m| m.name() == arg).unwrap_or_else(|| Self::cycle(&TsMode::ALL, self.rend.cfg.timestamp, 1));
                self.rend.cfg.timestamp = m;
                self.flash(&format!("timestamp {}", m.name()));
            }
            "hex" => {
                let m = HexMode::ALL.iter().copied().find(|m| m.name() == arg).unwrap_or_else(|| Self::cycle(&HexMode::ALL, self.rend.cfg.hex, 1));
                self.set_hex(m);
                self.flash(&format!("hex {}", m.name()));
            }
            "color" | "colors" => {
                let m = ColorMode::ALL.iter().copied().find(|m| m.name() == arg).unwrap_or_else(|| Self::cycle(&ColorMode::ALL, self.rend.cfg.color, 1));
                self.rend.cfg.color = m;
                self.flash(&format!("colors {}", m.name()));
            }
            "silence" => {
                if let Ok(s) = arg.parse::<f64>() {
                    self.rend.cfg.silence = true;
                    self.rend.cfg.silence_threshold = s.max(0.01);
                } else {
                    self.rend.cfg.silence = on_off(&arg, self.rend.cfg.silence);
                }
                self.flash(&format!("silence {} ({} s)", if self.rend.cfg.silence { "on" } else { "off" }, self.rend.cfg.silence_threshold));
            }
            "log" => {
                let want = on_off(&arg, self.logger.active());
                if !arg.is_empty() && !matches!(arg.as_str(), "on" | "off" | "1" | "0" | "yes" | "no") {
                    self.log_explicit = Some(PathBuf::from(&arg));
                    self.logger.stop();
                    self.start_log();
                } else if want != self.logger.active() {
                    self.toggle_log();
                }
            }
            "echo" => {
                self.cfg.input.local_echo = on_off(&arg, self.cfg.input.local_echo);
                self.flash(&format!("local echo {}", if self.cfg.input.local_echo { "on" } else { "off" }));
            }
            "enter" => {
                if let Some(m) = EnterMode::ALL.iter().copied().find(|m| m.name() == arg) {
                    self.cfg.input.enter = m;
                }
                self.flash(&format!("Enter sends {}", self.cfg.input.enter.name()));
            }
            "find" | "search" | "/" => {
                self.find.input.set(&arg);
                self.find.q.text = arg.clone();
                self.find_open();
            }
            "filter" | "only" | "grep" => {
                let v = if matches!(arg.as_str(), "off" | "-") { "" } else { arg.as_str() };
                let r = if v.is_empty() && name == "filter" { self.set_filter(Some(""), Some("")) } else { self.set_filter(Some(v), None) };
                match r {
                    Ok(m) => self.note(&m),
                    Err(e) => self.flash(&format!("bad pattern: {e}")),
                }
            }
            "hide" => {
                let v = if matches!(arg.as_str(), "off" | "-") { "" } else { arg.as_str() };
                match self.set_filter(None, Some(v)) {
                    Ok(m) => self.note(&m),
                    Err(e) => self.flash(&format!("bad pattern: {e}")),
                }
            }
            "trigger" | "triggers" | "t" => self.trigger_command(&arg),
            "mark" | "marks" | "bm" => self.mark_command(name, &arg),
            "autoscroll" | "freeze" => {
                let want_on = if name == "freeze" { false } else { on_off(&arg, self.paused_from.is_some()) };
                if want_on == self.paused_from.is_some() {
                    self.toggle_autoscroll();
                }
            }
            "wrap" => {
                self.rend.cfg.wrap = on_off(&arg, self.rend.cfg.wrap);
                self.tui_dirty = true;
            }
            "who" => self.who(&arg),
            "sniff" => match arg.as_str() {
                "off" | "stop" => self.stop_sniff(),
                p => self.start_sniff(p),
            },
            "pane" | "panes" => self.open_pane(matches!(arg.as_str(), "down" | "below" | "d")),
            "reconnect" => {
                let p = self.cfg.port.clone();
                self.port.send(PortCmd::Reopen(p));
                self.flash("reconnecting");
            }
            "split" | "sv" => {
                let want = on_off(&arg, self.rend.cfg.split);
                if want != self.rend.cfg.split {
                    self.toggle_split();
                }
            }
            "sendfile" | "sf" => self.start_send_file(&arg, false, false),
            "xmodem" | "sx" => self.start_send_file(&arg, true, false),
            "xmodem1k" | "sx1k" => self.start_send_file(&arg, true, true),
            "cancel" => self.cancel_transfer(),
            "write" | "w" => self.write_scrollback(&arg),
            "reset" => self.reset_pulse(arg.parse().ok()),
            "pause" => self.replay_command("pause", ""),
            "speed" => self.replay_command("speed", &arg),
            "info" | "stats" => self.open_overlay(Overlay::Info),
            "delay" => {
                // :delay CHAR_MS [LINE_MS]
                let v: Vec<u64> = arg.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                if let Some(c) = v.first() {
                    self.cfg.input.char_delay_ms = *c;
                }
                if let Some(l) = v.get(1) {
                    self.cfg.input.line_delay_ms = *l;
                }
                self.flash(&format!("send delays: {} ms per character, {} ms per line (files and paste)", self.cfg.input.char_delay_ms, self.cfg.input.line_delay_ms));
            }
            "tcp" => {
                let v = match arg.as_str() {
                    "" => if self.share.tcp_label().is_some() { String::new() } else { "7777".into() },
                    "off" | "0" => String::new(),
                    a => a.to_string(),
                };
                self.set_share(|s| s.tcp = String::new());
                if !v.is_empty() {
                    self.set_share(|s| s.tcp = v);
                }
            }
            "pty" | "vport" => {
                let v = match arg.as_str() {
                    "" => if self.share.pty_label().is_some() { String::new() } else { "/tmp/ttyAUTOCOM".into() },
                    "off" | "0" => String::new(),
                    a => a.to_string(),
                };
                self.set_share(|s| s.pty = String::new());
                if !v.is_empty() {
                    self.set_share(|s| s.pty = v);
                }
            }
            "raw" => self.set_mode(ScreenMode::Raw),
            "menu" => self.open_overlay(Overlay::Menu(Menu { sel: 0, edit: None, markers: None, msg: None })),
            "help" | "h" | "?" => self.open_overlay(Overlay::Help),
            "clear" | "cls" => self.clear_screen(),
            "save" => {
                let r = self.save_profile();
                self.flash(&r);
            }
            "break" => {
                self.port.send(PortCmd::Break(Duration::from_millis(250)));
                self.flash("BREAK sent");
            }
            "dtr" => {
                self.dtr = on_off(&arg, self.dtr);
                self.port.send(PortCmd::Dtr(self.dtr));
                self.flash(&format!("DTR {}", if self.dtr { "on" } else { "off" }));
            }
            "rts" => {
                self.rts = on_off(&arg, self.rts);
                self.port.send(PortCmd::Rts(self.rts));
                self.flash(&format!("RTS {}", if self.rts { "on" } else { "off" }));
            }
            "send" | "hexsend" => {
                // :send 01 02 ff  sends raw bytes
                let mut v = Vec::new();
                for h in arg.split_whitespace() {
                    match u8::from_str_radix(h.trim_start_matches("0x"), 16) {
                        Ok(b) => v.push(b),
                        Err(_) => {
                            self.flash("usage: :send 01 02 ff");
                            return;
                        }
                    }
                }
                self.send(v);
            }
            "" => {}
            _ => self.flash(&format!("unknown command :{name} (try :help)")),
        }
    }

    // ---------- overlays ----------

    pub(super) fn overlay_key(&mut self, k: KeyEvent) {
        self.tui_dirty = true;
        match self.overlay.as_ref() {
            Some(Overlay::Help) => {
                let page = self.page();
                match k.code {
                    KeyCode::Up | KeyCode::Char('k') => self.help_scroll = self.help_scroll.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => self.help_scroll = (self.help_scroll + 1).min(self.help_max),
                    KeyCode::PageUp => self.help_scroll = self.help_scroll.saturating_sub(page),
                    KeyCode::PageDown | KeyCode::Char(' ') => self.help_scroll = (self.help_scroll + page).min(self.help_max),
                    KeyCode::Home => self.help_scroll = 0,
                    KeyCode::End => self.help_scroll = self.help_max,
                    _ => {
                        self.help_scroll = 0;
                        self.close_overlay();
                    }
                }
            }
            Some(Overlay::Menu(_)) => self.menu_key(k),
            Some(Overlay::Picker(_)) => {
                let Some(Overlay::Picker(p)) = self.overlay.as_mut() else { return };
                match p.key(&k) {
                    PickResult::None => {}
                    PickResult::Cancel => self.close_overlay(),
                    PickResult::Chosen(spec) => {
                        let conn = p.conn_changed.then(|| p.conn.clone());
                        self.close_overlay();
                        if let Some(c) = conn {
                            self.apply_conn(&c, &spec);
                        }
                        self.choose_port(spec);
                    }
                    PickResult::Sniff(spec) => {
                        self.close_overlay();
                        self.start_sniff(&spec);
                    }
                }
            }
            Some(Overlay::Profiles { .. }) => self.profiles_key(k),
            Some(Overlay::FindList { sel }) => {
                let sel = *sel;
                self.find_list_key(k, sel);
            }
            Some(Overlay::Info) => {
                let page = self.page();
                match k.code {
                    KeyCode::Up | KeyCode::Char('k') => self.info_scroll = self.info_scroll.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => self.info_scroll += 1,
                    KeyCode::PageUp => self.info_scroll = self.info_scroll.saturating_sub(page),
                    KeyCode::PageDown | KeyCode::Char(' ') => self.info_scroll += page,
                    KeyCode::Char('r') => {
                        self.stats.rx_peak = 0.0;
                        self.stats.tx_peak = 0.0;
                        self.stats.longest_gap = Duration::ZERO;
                        self.status_msg = Some(("Peaks reset".into(), Instant::now()));
                    }
                    _ => {
                        self.info_scroll = 0;
                        self.close_overlay();
                    }
                }
            }
            Some(Overlay::Marks { sel }) => {
                let sel = *sel;
                self.marks_list_key(k, sel);
            }
            Some(Overlay::Busy(_)) => self.busy_key(k),
            Some(Overlay::Prompt { .. }) => {
                let Some(Overlay::Prompt { input }) = self.overlay.take() else { return };
                self.overlay = Some(Overlay::Prompt { input: InputLine::new() });
                self.prompt_key(k, input);
            }
            None => {}
        }
    }

    fn new_picker(&self) -> Picker {
        let c = self.current_config();
        Picker::new(&self.cfg.port, crate::ui::picker::Conn::from_config(&c, self.baud), false)
    }

    /// Settings chosen in the port picker: used for the port about to open, and kept in the profile.
    fn apply_conn(&mut self, c: &crate::ui::picker::Conn, spec: &str) {
        let mut cfg = self.cfg.clone();
        c.apply(&mut cfg);
        (self.cfg.data_bits, self.cfg.parity, self.cfg.stop_bits, self.cfg.flow) = (cfg.data_bits, cfg.parity.clone(), cfg.stop_bits, cfg.flow.clone());
        self.cfg.baud = c.baud;
        self.line = LineSettings::from_config(&self.cfg);
        self.baud = c.baud;
        self.det.manual(c.baud);
        self.det.set_enabled(c.autobaud);
        self.det.current = c.baud;
        self.dtr = c.dtr;
        self.rts = c.rts;
        self.port.send(PortCmd::Dtr(c.dtr));
        self.port.send(PortCmd::Rts(c.rts));
        self.port.send(PortCmd::Configure { spec: spec.to_string(), baud: c.baud, line: self.line.clone() });
        if let Some(p) = self.target_profile() {
            let _ = c.save(&p);
        }
        self.note(&format!("{spec}: {}", c.short()));
    }

    /// Use this port from now on and remember it in the active profile.
    fn choose_port(&mut self, spec: String) {
        self.cfg.port = spec.clone();
        if self.sniffing {
            self.stop_sniff();
        } else {
            self.port.send(PortCmd::Reopen(spec.clone()));
        }
        if let Some(p) = self.target_profile() {
            match config::set_key(&p, "port", &spec) {
                Ok(()) => self.note(&format!("port {spec} (saved as default in {})", p.display())),
                Err(e) => self.note_styled(&format!("port {spec}; could not save default: {e:#}"), &crate::theme::get().error),
            }
        }
    }

    fn profiles_key(&mut self, k: KeyEvent) {
        let Some(Overlay::Profiles { sel, items, msg }) = self.overlay.as_mut() else { return };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = Some(Overlay::Menu(Menu { sel: MENU.iter().position(|x| *x == MI::Profile).unwrap_or(1), edit: None, markers: None, msg: None }));
            }
            KeyCode::Up => *sel = sel.saturating_sub(1),
            KeyCode::Down => *sel = (*sel + 1).min(items.len().saturating_sub(1)),
            KeyCode::Enter => {
                let Some(path) = items.get(*sel).cloned() else { return };
                match config::load(&path) {
                    Ok(c) => {
                        self.apply_config(c, path.clone());
                        self.overlay = Some(Overlay::Menu(Menu { sel: MENU.iter().position(|x| *x == MI::Profile).unwrap_or(1), edit: None, markers: None, msg: Some(format!("opened {}", path.display())) }));
                        self.sync_screen_mode();
                    }
                    Err(e) => *msg = Some(format!("{e:#}")),
                }
            }
            _ => {}
        }
        self.tui_dirty = true;
    }

    /// Switch to the settings of another profile, live.
    fn apply_config(&mut self, c: Config, path: PathBuf) {
        let line = LineSettings::from_config(&c);
        let port_changed = c.port != self.cfg.port || line != self.line;
        let mut out = Vec::new();
        self.rend.set_hex(c.display.hex, &mut out);
        self.emit(out);
        let rules = c.display.rules.clone();
        self.rend.cfg = c.display.clone();
        self.rend.set_rules(rules);
        let history = self.det.history.clone();
        self.det = Detector::new(c.autobaud.clone(), c.baud);
        self.det.history = history;
        if let Ok(pc) = keys::parse_prefix(&c.input.prefix) {
            self.prefix = pc;
        }
        self.mode = c.display.mode;
        if port_changed {
            self.port.send(PortCmd::Configure { spec: c.port.clone(), baud: c.baud, line: line.clone() });
        } else if c.baud != self.baud {
            self.port.send(PortCmd::SetBaud(c.baud));
        }
        self.line = line;
        self.baud = c.baud;
        let log_on = c.log.enabled;
        crate::theme::set(&c.theme);
        self.bindings = compile_bindings(&c.keys);
        self.triggers.set(&c.triggers);
        self.triggers.enabled = c.triggers_enabled;
        if c.dtr != self.dtr {
            self.dtr = c.dtr;
            self.port.send(PortCmd::Dtr(c.dtr));
        }
        if c.rts != self.rts {
            self.rts = c.rts;
            self.port.send(PortCmd::Rts(c.rts));
        }
        let (show, hide) = (c.display.show_only.clone(), c.display.hide.clone());
        let (old_share, new_share) = (self.cfg.share.clone(), c.share.clone());
        self.cfg = c;
        self.apply_share(&old_share, &new_share);
        let _ = self.set_filter(Some(&show), Some(&hide));
        // Settings that act on the terminal or the screen, not only on what is drawn.
        if self.interactive && self.rend.cfg.disk_history != self.screen.disk_history().is_some() {
            let _ = self.screen.set_disk_history(self.rend.cfg.disk_history);
            self.disk_vis.set((0, u64::MAX, 0));
        }
        self.sync_mouse();
        self.set_title_on(self.rend.cfg.title);
        if log_on && !self.logger.active() {
            self.start_log();
        }
        self.profile_path = Some(path.clone());
        self.note(&format!("profile {}", path.display()));
    }

    fn menu_value(&self, it: MI) -> String {
        let onoff = |b: bool| if b { "On" } else { "Off" }.to_string();
        match it {
            MI::Port => format!("{}{}", self.cfg.port, self.port_name.as_ref().filter(|n| **n != self.cfg.port).map(|n| format!("  ({n})")).unwrap_or_default()),
            MI::Baud => format!("{} {}{}", self.baud, self.line.short(), if self.connected { "" } else { "  (disconnected)" }),
            MI::Autobaud => onoff(self.det.cfg.enabled),
            MI::Scan => config::baud_list_string(&self.det.cfg.scan),
            MI::Wide => onoff(self.det.cfg.wide_scan),
            MI::Markers => {
                if self.det.cfg.markers.is_empty() {
                    "none  (Enter to add)".into()
                } else {
                    self.det.cfg.markers.iter().map(|m| format!("{}→{}", m.pattern, m.baud)).collect::<Vec<_>>().join(", ")
                }
            }
            MI::Dtr => onoff(self.dtr),
            MI::Rts => onoff(self.rts),
            MI::Mode => self.mode.name().into(),
            MI::Ts => self.rend.cfg.timestamp.name().into(),
            MI::TsFmt => {
                if self.rend.cfg.timestamp_format.is_empty() {
                    "(default)".into()
                } else {
                    self.rend.cfg.timestamp_format.clone()
                }
            }
            MI::Silence => onoff(self.rend.cfg.silence),
            MI::SilenceThr => format!("{}", self.rend.cfg.silence_threshold),
            MI::Hex => self.rend.cfg.hex.name().into(),
            MI::Color => self.rend.cfg.color.name().into(),
            MI::RxCr => self.rend.cfg.rx_cr.name().into(),
            MI::Enter => self.cfg.input.enter.name().into(),
            MI::Backspace => self.cfg.input.backspace.name().into(),
            MI::Echo => onoff(self.cfg.input.local_echo),
            MI::Log => match &self.logger.path {
                Some(p) => format!("on  {}", p.display()),
                None => "off".into(),
            },
            MI::LogDir => self.cfg.log.dir.clone(),
            MI::LogRaw => onoff(self.cfg.log.raw),
            MI::Help | MI::Find | MI::Info | MI::Command => "Enter".into(),
            MI::AClear => "Enter  (Ctrl-T k)".into(),
            MI::AMark => "Enter  (Ctrl-T M, jump with Ctrl-T [ ])".into(),
            MI::AMarks => format!("Enter  ({} set, Ctrl-T B)", self.marks.len()),
            MI::AWrite => "Enter  (Ctrl-T w)".into(),
            MI::ASendFile => "Enter  (Ctrl-T f)".into(),
            MI::AXmodem => "Enter  (Ctrl-T X)".into(),
            MI::ABreak => "Enter  (Ctrl-T b)".into(),
            MI::AReset => "Enter  (Ctrl-T R)".into(),
            MI::AReconnect => "Enter".into(),
            MI::APaneRight => "Enter  (Ctrl-T |)".into(),
            MI::APaneDown => "Enter  (Ctrl-T \")".into(),
            MI::AWho => "Enter  (:who)".into(),
            MI::ASniff => if self.sniffing { "on  (Enter stops, :sniff off)".into() } else { "Enter  (:sniff, Linux USB adapters)".into() },
            MI::ADetach => if std::env::var_os(crate::session::ENV).is_some() { "Enter  (Ctrl-T D; back with autocom -A)".into() } else { "Start autocom with -S to use this".into() },
            MI::AQuit => "Enter  (Ctrl-T q)".into(),
            MI::Wrap => onoff(self.rend.cfg.wrap),
            MI::Autoscroll => if self.paused_from.is_some() { "Off (paused)  Ctrl-T Space".into() } else { "On  Ctrl-T Space".into() },
            MI::ShowOnly => if self.rend.cfg.show_only.is_empty() { "(all lines)  Enter, e.g. error|warn".into() } else { self.rend.cfg.show_only.clone() },
            MI::Hide => if self.rend.cfg.hide.is_empty() { "(none)  Enter, e.g. heartbeat".into() } else { self.rend.cfg.hide.clone() },
            MI::Split => onoff(self.rend.cfg.split),
            MI::Timing => format!("{}  Ctrl-T T", onoff(self.rend.cfg.timing)),
            MI::TimingGap => format!("{}", self.rend.cfg.timing_gap_ms),
            MI::Title => onoff(self.rend.cfg.title),
            MI::DiskHistory => match self.screen.disk_history() {
                Some((n, _)) => format!("On  ({n} older lines on disk, {} in memory)", self.screen.mem_len()),
                None => format!("Off  (only the last {} lines)", self.screen.max),
            },
            MI::Mouse => format!("{}  (full-screen view; Shift+drag selects as usual)", onoff(self.cfg.input.mouse)),
            MI::CharDelay => format!("{}", self.cfg.input.char_delay_ms),
            MI::LineDelay => format!("{}", self.cfg.input.line_delay_ms),
            MI::ResetLine => format!("{} off for {} ms", self.cfg.input.reset_line.to_uppercase(), self.cfg.input.reset_ms),
            MI::Triggers => {
                let n = self.triggers.list.len();
                if n == 0 { "none  (see help: :trigger add)".into() } else { format!("{}  ({n} defined, :trigger list)", onoff(self.triggers.enabled)) }
            }
            MI::Profile => self.target_profile().map(|p| p.display().to_string()).unwrap_or_else(|| "(none)".into()),
            MI::Save => "Enter".into(),
            MI::SaveAs => "Enter to type a name, e.g. myboard  or  ./autocom.toml".into(),
            MI::AskPort => onoff(self.cfg.ask_port),
            MI::ShareTcp => match self.share.tcp_label() {
                Some(a) => format!("{a}  ({} client(s))", self.share.clients()),
                None => "Off  (Enter, e.g. 7777)".into(),
            },
            MI::SharePty => match self.share.pty_label() {
                Some(l) => l.to_string(),
                None if cfg!(unix) => "Off  (Enter, e.g. /tmp/ttyAUTOCOM)".into(),
                None => "Linux and macOS only".into(),
            },
            MI::ShareWrite => onoff(self.cfg.share.allow_write),
            MI::ShareShow => onoff(self.cfg.share.show_tx),
            _ => String::new(),
        }
    }

    /// Change a value with ←/→ or Enter. Returns false if the item needs a text edit instead.
    fn menu_change(&mut self, it: MI, dir: i32) -> bool {
        match it {
            MI::Baud => self.step_baud(dir),
            MI::Autobaud => {
                let on = !self.det.cfg.enabled;
                self.det.set_enabled(on);
                self.det.current = self.baud;
            }
            MI::Wide => self.det.cfg.wide_scan = !self.det.cfg.wide_scan,
            MI::Dtr => {
                self.dtr = !self.dtr;
                self.port.send(PortCmd::Dtr(self.dtr));
            }
            MI::Rts => {
                self.rts = !self.rts;
                self.port.send(PortCmd::Rts(self.rts));
            }
            MI::Mode => {
                let m = Self::cycle(&ScreenMode::ALL, self.mode, dir);
                self.mode = m;
                self.rend.cfg.mode = m;
            }
            MI::Ts => self.rend.cfg.timestamp = Self::cycle(&TsMode::ALL, self.rend.cfg.timestamp, dir),
            MI::Silence => self.rend.cfg.silence = !self.rend.cfg.silence,
            MI::Hex => {
                let m = Self::cycle(&HexMode::ALL, self.rend.cfg.hex, dir);
                self.set_hex(m);
            }
            MI::Color => self.rend.cfg.color = Self::cycle(&ColorMode::ALL, self.rend.cfg.color, dir),
            MI::RxCr => self.rend.cfg.rx_cr = Self::cycle(&CrMode::ALL, self.rend.cfg.rx_cr, dir),
            MI::Enter => self.cfg.input.enter = Self::cycle(&EnterMode::ALL, self.cfg.input.enter, dir),
            MI::Backspace => self.cfg.input.backspace = Self::cycle(&BackspaceMode::ALL, self.cfg.input.backspace, dir),
            MI::Echo => self.cfg.input.local_echo = !self.cfg.input.local_echo,
            MI::Log => self.toggle_log(),
            MI::LogRaw => self.cfg.log.raw = !self.cfg.log.raw,
            MI::ShareWrite => self.cfg.share.allow_write = !self.cfg.share.allow_write,
            MI::Triggers => self.triggers.enabled = !self.triggers.enabled,
            MI::Split => {
                self.rend.cfg.split = !self.rend.cfg.split;
                self.scroll = 0;
            }
            MI::Wrap => self.rend.cfg.wrap = !self.rend.cfg.wrap,
            MI::Autoscroll => self.toggle_autoscroll(),
            MI::Timing => self.rend.cfg.timing = !self.rend.cfg.timing,
            MI::TimingGap => {
                let v = self.rend.cfg.timing_gap_ms;
                let steps = [0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 500.0];
                let i = steps.iter().position(|x| *x >= v).unwrap_or(steps.len() - 1) as i32;
                self.rend.cfg.timing_gap_ms = steps[(i + dir).clamp(0, steps.len() as i32 - 1) as usize];
            }
            MI::Title => self.set_title_on(!self.rend.cfg.title),
            MI::DiskHistory => {
                let on = self.screen.disk_history().is_none();
                self.rend.cfg.disk_history = on;
                if let Err(e) = self.screen.set_disk_history(on) {
                    self.flash(&format!("history file: {e}"));
                }
                self.disk_vis.set((0, u64::MAX, 0));
            }
            MI::Mouse => {
                self.cfg.input.mouse = !self.cfg.input.mouse;
                self.sync_mouse();
            }
            MI::ResetLine => {
                let all = ["dtr", "rts", "both"];
                let i = all.iter().position(|x| *x == self.cfg.input.reset_line).unwrap_or(0) as i32;
                self.cfg.input.reset_line = all[(i + dir).rem_euclid(3) as usize].into();
            }
            MI::ShareShow => self.cfg.share.show_tx = !self.cfg.share.show_tx,
            MI::AskPort => {
                self.cfg.ask_port = !self.cfg.ask_port;
                if let Some(p) = self.target_profile() {
                    let _ = config::set_key_bool(&p, "ask_port", self.cfg.ask_port);
                }
            }
            MI::SilenceThr => {
                let s = (self.rend.cfg.silence_threshold + 0.5 * dir as f64).max(0.5);
                self.rend.cfg.silence_threshold = s;
            }
            _ => return false,
        }
        true
    }

    fn menu_commit(&mut self, it: MI, text: &str) -> Result<Option<String>, String> {
        let t = text.trim();
        match it {
            MI::Port => {
                if t.is_empty() {
                    return Err("port cannot be empty".into());
                }
                self.cfg.port = t.to_string();
                self.port.send(PortCmd::Reopen(t.to_string()));
            }
            MI::Baud => {
                let b: u32 = t.parse().map_err(|_| format!("not a baud rate: {t}"))?;
                if b == 0 {
                    return Err("baud must be > 0".into());
                }
                self.set_baud_manual(b);
            }
            MI::Scan => {
                let v = config::parse_baud_list(t).map_err(|e| e.to_string())?;
                self.det.cfg.scan = v;
            }
            MI::TsFmt => {
                // Validate the format by rendering it once.
                let mut s = String::new();
                use std::fmt::Write;
                if !t.is_empty() && write!(s, "{}", chrono::Local::now().format(t)).is_err() {
                    return Err(format!("bad strftime format: {t}"));
                }
                self.rend.cfg.timestamp_format = t.to_string();
            }
            MI::SilenceThr => {
                let s: f64 = t.parse().map_err(|_| format!("not a number: {t}"))?;
                if s <= 0.0 {
                    return Err("must be > 0".into());
                }
                self.rend.cfg.silence_threshold = s;
            }
            MI::TimingGap => {
                let v: f64 = t.parse().map_err(|_| format!("not a number: {t}"))?;
                if v <= 0.0 {
                    return Err("must be > 0".into());
                }
                self.rend.cfg.timing_gap_ms = v;
            }
            MI::LogDir => self.cfg.log.dir = if t.is_empty() { ".".into() } else { t.to_string() },
            MI::ShowOnly => return self.set_filter(Some(t), None).map(Some),
            MI::Hide => return self.set_filter(None, Some(t)).map(Some),
            MI::CharDelay | MI::LineDelay => {
                let v: u64 = if t.is_empty() { 0 } else { t.parse().map_err(|_| format!("not a number: {t}"))? };
                if it == MI::CharDelay {
                    self.cfg.input.char_delay_ms = v;
                } else {
                    self.cfg.input.line_delay_ms = v;
                }
            }
            MI::ShareTcp | MI::SharePty => {
                let v = if matches!(t, "off" | "0" | "-") { String::new() } else { t.to_string() };
                if it == MI::ShareTcp && !v.is_empty() {
                    crate::share::parse_addr(&v)?;
                }
                // Same value again: restart it (e.g. after the link was removed).
                if it == MI::ShareTcp {
                    self.set_share(|s| s.tcp = String::new());
                    self.set_share(|s| s.tcp = v);
                } else {
                    self.set_share(|s| s.pty = String::new());
                    self.set_share(|s| s.pty = v);
                }
            }
            MI::SaveAs => {
                let p = config::profile_path(t).ok_or("no config folder")?;
                config::save(&self.current_config(), &p).map_err(|e| format!("{e:#}"))?;
                self.profile_path = Some(p.clone());
                return Ok(Some(format!("saved {} (now the active profile)", p.display())));
            }
            _ => {}
        }
        Ok(None)
    }

    fn menu_key(&mut self, k: KeyEvent) {
        let Some(Overlay::Menu(mut m)) = self.overlay.take() else { return };
        self.overlay = Some(Overlay::Menu(Menu { sel: m.sel, edit: None, markers: None, msg: None }));
        let mut close = false;
        if let Some(mut me) = m.markers.take() {
            let (keep, msg) = self.marker_key(&mut me, k);
            m.msg = msg;
            if keep {
                m.markers = Some(me);
            }
        } else if let Some((mut buf, mut cur)) = m.edit.take() {
            match edit_key(&mut buf, &mut cur, &k) {
                EditResult::Continue => m.edit = Some((buf, cur)),
                EditResult::Cancel => {}
                EditResult::Commit => {
                    let it = MENU[m.sel];
                    match self.menu_commit(it, &buf) {
                        Err(e) => {
                            m.msg = Some(e);
                            m.edit = Some((buf, cur));
                        }
                        Ok(msg) => m.msg = msg,
                    }
                }
            }
        } else {
            let it = MENU[m.sel];
            match k.code {
                KeyCode::Esc | KeyCode::Char('q') => close = true,
                KeyCode::Char(c) if keys::is_ctrl(&k, 'c') || (c == 'm' && k.modifiers.contains(KeyModifiers::CONTROL)) => close = true,
                KeyCode::Up | KeyCode::Char('k') => m.sel = step_sel(m.sel, -1),
                KeyCode::Down | KeyCode::Char('j') => m.sel = step_sel(m.sel, 1),
                KeyCode::PageUp | KeyCode::Home => m.sel = 0,
                KeyCode::PageDown | KeyCode::End => m.sel = MENU.len() - 1,
                KeyCode::Char('s') => m.msg = Some(self.save_profile()),
                KeyCode::Left => {
                    m.msg = None;
                    self.menu_change(it, -1);
                }
                KeyCode::Right | KeyCode::Char(' ') => {
                    m.msg = None;
                    self.menu_change(it, 1);
                }
                KeyCode::Enter => {
                    m.msg = None;
                    if it.action() {
                        self.overlay = None;
                        self.sync_screen_mode();
                        self.menu_action(it);
                        self.tui_dirty = true;
                        return;
                    } else if it == MI::Help {
                        self.overlay = Some(Overlay::Help);
                        self.tui_dirty = true;
                        return;
                    } else if it == MI::Find {
                        self.find_open();
                        return;
                    } else if it == MI::Info {
                        self.overlay = Some(Overlay::Info);
                        self.tui_dirty = true;
                        return;
                    } else if it == MI::Command {
                        self.overlay = None;
                        self.open_prompt("");
                        return;
                    } else if it == MI::Save {
                        m.msg = Some(self.save_profile());
                    } else if it == MI::Port {
                        self.overlay = Some(Overlay::Picker(self.new_picker()));
                        self.tui_dirty = true;
                        return;
                    } else if it == MI::Profile {
                        let items = config::list_profiles();
                        let cur = self.target_profile();
                        let sel = items.iter().position(|p| Some(p) == cur.as_ref()).unwrap_or(0);
                        self.overlay = Some(Overlay::Profiles { sel, items, msg: None });
                        self.tui_dirty = true;
                        return;
                    } else if it == MI::Markers {
                        m.markers = Some(MarkerEditor { sel: 0, edit: None });
                    } else if it.editable() {
                        let v = match it {
                            MI::Port => self.cfg.port.clone(),
                            MI::Baud => self.baud.to_string(),
                            MI::TsFmt => self.rend.cfg.timestamp_format.clone(),
                            MI::SaveAs => String::new(),
                            MI::ShowOnly => self.rend.cfg.show_only.clone(),
                            MI::Hide => self.rend.cfg.hide.clone(),
                            MI::ShareTcp => self.cfg.share.tcp.clone(),
                            MI::SharePty => if self.cfg.share.pty.is_empty() && cfg!(unix) { "/tmp/ttyAUTOCOM".into() } else { self.cfg.share.pty.clone() },
                            _ => self.menu_value(it),
                        };
                        let n = v.chars().count();
                        m.edit = Some((v, n));
                    } else {
                        self.menu_change(it, 1);
                    }
                }
                _ => {}
            }
        }
        if close {
            self.overlay = None;
            self.sync_screen_mode();
            self.tui_dirty = true;
        } else {
            self.overlay = Some(Overlay::Menu(m));
            // The menu may have switched the screen mode.
            self.sync_screen_mode();
        }
    }

    /// Returns (stay in the marker editor, message).
    fn marker_key(&mut self, me: &mut MarkerEditor, k: KeyEvent) -> (bool, Option<String>) {
        let n = self.det.cfg.markers.len();
        if let Some((mut buf, mut cur)) = me.edit.take() {
            match edit_key(&mut buf, &mut cur, &k) {
                EditResult::Continue => me.edit = Some((buf, cur)),
                EditResult::Cancel => {}
                EditResult::Commit => match parse_marker(&buf) {
                    Ok(mk) => {
                        let mut v = self.det.cfg.markers.clone();
                        if me.sel < v.len() {
                            v[me.sel] = mk;
                        } else {
                            v.push(mk);
                        }
                        self.det.set_markers(v);
                    }
                    Err(e) => {
                        me.edit = Some((buf, cur));
                        return (true, Some(e));
                    }
                },
            }
            return (true, None);
        }
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') => return (false, None),
            KeyCode::Up => me.sel = me.sel.saturating_sub(1),
            KeyCode::Down => me.sel = (me.sel + 1).min(n),
            KeyCode::Enter => {
                let v = if me.sel < n { format!("{} => {}", self.det.cfg.markers[me.sel].pattern, self.det.cfg.markers[me.sel].baud) } else { String::new() };
                let c = v.chars().count();
                me.edit = Some((v, c));
            }
            KeyCode::Char('a') => {
                me.sel = n;
                me.edit = Some((String::new(), 0));
            }
            KeyCode::Delete | KeyCode::Char('d') if me.sel < n => {
                let mut v = self.det.cfg.markers.clone();
                v.remove(me.sel);
                self.det.set_markers(v);
            }
            _ => {}
        }
        (true, None)
    }

    fn target_profile(&self) -> Option<PathBuf> {
        self.profile_path.clone().or_else(config::default_path)
    }

    fn current_config(&self) -> Config {
        let mut c = self.cfg.clone();
        c.baud = self.baud;
        c.display = self.rend.cfg.clone();
        c.display.mode = self.mode;
        c.autobaud = self.det.cfg.clone();
        c.triggers = self.triggers.configs();
        c.triggers_enabled = self.triggers.enabled;
        c.dtr = self.dtr;
        c.rts = self.rts;
        // Saved as it is now: a log that is running starts again next time.
        c.log.enabled = self.logger.active();
        c
    }

    fn save_profile(&mut self) -> String {
        let Some(p) = self.target_profile() else { return "no config folder found".into() };
        match config::save(&self.current_config(), &p) {
            Ok(()) => format!("saved {}", p.display()),
            Err(e) => format!("save failed: {e:#}"),
        }
    }

    // ---------- drawing ----------

    fn status(&self) -> StatusInfo {
        let pre = self.prefix.to_ascii_uppercase();
        let mut left: Vec<(String, Style)> = Vec::new();
        left.push((" autocom ".into(), Style::default().fg(Color::Black).bg(crate::theme::get().accent).add_modifier(Modifier::BOLD)));
        let (pname, pst) = if self.sniffing && !self.connected {
            (format!("{} (sniff, starting)", self.cfg.port), Style::default().fg(Color::LightYellow))
        } else if self.connected {
            (self.port_name.clone().unwrap_or_default(), Style::default().fg(Color::White))
        } else {
            (format!("{} (waiting)", self.cfg.port), Style::default().fg(Color::LightRed))
        };
        left.push((format!(" {pname} "), pst));
        let speed = if !self.sniffing {
            format!("{} {} ", self.baud, self.line.short())
        } else if self.baud == 0 {
            "baud ? ".to_string()
        } else {
            format!("{} ", self.baud)
        };
        left.push((speed, Style::default().fg(Color::LightYellow).add_modifier(Modifier::BOLD)));
        let (ab, abst) = if !self.det.cfg.enabled {
            ("AUTO off", Style::default().fg(Color::DarkGray))
        } else if self.det.is_scanning() {
            ("AUTO scanning", Style::default().fg(Color::LightMagenta).add_modifier(Modifier::BOLD))
        } else {
            ("AUTO", Style::default().fg(Color::LightGreen))
        };
        left.push((format!("│ {ab} "), abst));
        left.push((format!("│ ts {} ", self.rend.cfg.timestamp.name()), Style::default()));
        if self.rend.cfg.hex != HexMode::Off {
            left.push((format!("│ hex {} ", self.rend.cfg.hex.name()), Style::default().fg(Color::LightBlue)));
        }
        if self.sniffing {
            left.push(("│ SNIFF ".into(), Style::default().fg(Color::Black).bg(Color::LightYellow).add_modifier(Modifier::BOLD)));
        }
        if self.share.active() {
            let mut w = Vec::new();
            if let Some(a) = self.share.tcp_label() {
                w.push(format!("tcp {}", a.rsplit_once(':').map(|x| x.1).unwrap_or(a)));
            }
            if self.share.pty_label().is_some() {
                w.push("vport".to_string());
            }
            left.push((format!("│ SHARE {} ", w.join("+")), Style::default().fg(Color::LightCyan)));
        }
        if let Some(n) = std::env::var_os(crate::session::ENV) {
            left.push((format!("│ BG {} ", n.to_string_lossy()), Style::default().fg(Color::LightGreen)));
        }
        if let Some(from) = self.paused_from {
            left.push((format!("│ PAUSED +{} ", self.screen.pushed.saturating_sub(from)), Style::default().fg(Color::Black).bg(Color::LightYellow).add_modifier(Modifier::BOLD)));
        }
        if !self.marks.is_empty() {
            left.push((format!("│ marks {} ", self.marks.len()), Style::default().fg(crate::theme::get().accent)));
        }
        if self.browse.is_some() {
            left.push(("│ BOOKMARKS ↑↓ [ ] m Esc ".into(), Style::default().fg(Color::Black).bg(crate::theme::get().accent)));
        }
        if self.filter.active() {
            left.push(("│ FILTER ".into(), Style::default().fg(Color::LightMagenta).add_modifier(Modifier::BOLD)));
        }
        if !self.triggers.list.is_empty() && self.triggers.enabled {
            left.push((format!("│ trig {} ", self.triggers.list.len()), Style::default().fg(Color::Gray)));
        }
        if let Some(t) = &self.transfer {
            left.push((format!("│ {} {}% ", t.what, t.percent()), Style::default().fg(Color::Black).bg(Color::LightGreen)));
        }
        if let Some(r) = &self.replay {
            let pct = (r.done * 100).checked_div(r.total).unwrap_or(0);
            left.push((format!("│ REPLAY {pct}% {}x{} ", r.speed, if r.paused { " paused" } else { "" }), Style::default().fg(Color::Black).bg(Color::LightCyan)));
        }
        if self.logger.active() {
            left.push(("│ LOG ".into(), Style::default().fg(Color::LightRed).add_modifier(Modifier::BOLD)));
        }
        if self.scroll > 0 {
            left.push((format!("│ scroll -{} (Esc) ", self.scroll), Style::default().fg(Color::LightYellow)));
        }
        let right = if self.prefix_armed {
            left.push((format!("│ Ctrl-{pre} … "), Style::default().fg(Color::Black).bg(Color::Yellow)));
            "q quit  m menu  ? help ".to_string()
        } else if let Some((m, _)) = &self.status_msg {
            format!("{m} ")
        } else {
            format!("rx {} tx {}  Ctrl-{pre} m menu  ? help ", human(self.rx_bytes), human(self.tx_bytes))
        };
        StatusInfo { left, right }
    }

    fn help_lines(&self) -> Vec<String> {
        let p = format!("Ctrl-{}", self.prefix.to_ascii_uppercase());
        let mut v: Vec<String> = Vec::new();
        let mut add = |x: &str| v.push(x.replace("PFX", &p));
        add("## Commands: press PFX, let go, then the key");
        add("  q   Quit. Ctrl-X does the same.");
        add("  m   Settings menu: port, baud, autobaud, display, log, sharing, profiles.");
        add("  o   Choose another port. The choice becomes the default for next time. Tab in that list");
        add("      sets baud, data/parity/stop, flow, autobaud, DTR and RTS before connecting (b: type a baud).");
        add("  i   Switch between raw mode and input-line mode (see below).");
        add("  a   Autobaud on/off. Turn it off for binary data; the baud stays as it is.");
        add("  + - Next / previous baud rate (also turns the change into a manual choice).");
        add("  t   Timestamp: off, time, date and time, relative (since start), delta (since last line).");
        add("  s   Silence lines on/off: '---- silence 3.2 s ----' when the board goes quiet.");
        add("  h   Hex view: off, dump (hex + ASCII, 16 bytes a row), escaped (shows \\r \\n \\xNN).");
        add("  c   Colors: all, rules only, device colors only, off.");
        add("  l   Start / stop the log file. Its name is printed when it starts.");
        add("  e   Local echo: show what you type (for boards that do not echo).");
        add("  n   What Enter sends: CR, LF or CR LF.");
        add("  d r Toggle DTR / RTS (many boards reset or enter the bootloader on these).");
        add("  b   Send a BREAK (250 ms).");
        add("  k   Clear the screen. Ctrl-L does the same.");
        add("  /   Search everything received (see Search below). Ctrl-F in input-line mode.");
        add("  :   Type an autocom command (the same commands as ':' lines, listed below).");
        add("  F   Filter: show only / hide lines matching a pattern (prompt with :filter).");
        add("  S   Session info: port, USB details, modem lines, rates, errors, counters (also I).");
        add("  f   Send a text file (asks for the name). While sending, PFX f cancels.");
        add("  X   Send a file with XMODEM (asks for the name). While sending, PFX X cancels.");
        add("  R   Reset the board: pulses DTR (or RTS, menu > Reset pulse) off for 100 ms.");
        add("  w   Save the scrollback to a text file.");
        add("  v   Split view: text on the left, the same bytes in hex on the right, scrolling together.");
        add("  M   Bookmark a line (the newest, the one at the bottom of a scrolled view, or the search match).");
        add("  [ ] Jump to the previous / next bookmark.  B  list of bookmarks.");
        add("  Space  Autoscroll on/off: pause the view without losing data (it is still logged).");
        add("  W   Wrap long lines on/off in the full-screen view.");
        add("  T   Timing view on/off: each line ends with <bytes, time from first to last byte>,");
        add("      and pauses inside a line show where they happened as <+3.20 ms>.");
        add("  D   Detach: leave autocom running in the background (started with -S); autocom -A comes back.");
        add("  |   Open a second port in a pane on the right (this window goes on in the left pane).");
        add("  \"   The same, with the new pane below.");
        add("  p   Replay only: pause / resume.");
        add("  ?   This help.");
        add("  PFX twice sends PFX itself to the board.");
        add("");
        add("## Raw mode (the default)");
        add("  Every key goes to the board at once, like a plain serial console.");
        add("  Ctrl-C, Tab, arrows and Backspace go to the board too, so its shell works normally.");
        add("  Output is shown as soon as it arrives; a prompt without a newline appears right away.");
        add("");
        add("## Input-line mode (PFX i)");
        add("  Output above, your line below. Edit the line, Enter sends it with the Enter ending.");
        add("  Up/Down: history.  PgUp/PgDn or Shift+Up/Down: scroll back.  Esc: back to the bottom.");
        add("  Ctrl-C and Ctrl-D still go to the board.");
        add("  Lines starting with ':' are commands for autocom (to send a ':' type '::'):");
        add("    :baud 460800        set the baud by hand");
        add("    :auto on|off        autobaud");
        add("    :ts time|datetime|relative|delta|off");
        add("    :hex dump|escaped|off     :color all|rules|device|off");
        add("    :log [file]         start a log (optionally with this file name)");
        add("    :silence 2.5        silence lines after 2.5 s");
        add("    :enter cr|lf|crlf   :echo on|off   :dtr on|off   :rts on|off   :break");
        add("    :send 01 02 ff      send raw bytes given in hex");
        add("    :save               save settings to the active profile");
        add("    :tcp 7777 | :tcp off       share the port over TCP (see below)");
        add("    :pty /tmp/ttyAUTOCOM | :pty off   share it as a virtual serial port");
        add("    :find TEXT          search      :filter REGEX  :hide REGEX  :filter off");
        add("    :trigger ...        triggers (see below)");
        add("    :sendfile FILE      send a text file    :xmodem FILE  :xmodem1k FILE   :cancel");
        add("    :delay 5 50         pause 5 ms per character and 50 ms per line when sending files/pasting");
        add("    :write [FILE]       save the scrollback      :reset [ms]  pulse DTR/RTS");
        add("    :info               session info     :speed 4  :pause   (replay)");
        add("    :pane [down]        open another port in a pane on the right (or below)");
        add("    :who [PORT]         who has the port open    :sniff [PORT] | :sniff off   watch it instead");
        add("    :raw  :menu  :clear  :help  :q");
        add("");
        add("## Search (PFX /)");
        add("  Searches every line still in memory (up to 200 000 by default, display.scrollback),");
        add("  as it is shown, while new lines keep arriving. Results are highlighted.");
        add("  Type to search; the newest match is selected.  Enter / Down: next (newer).  Up: previous (older).");
        add("  Alt-C match case   Alt-W whole word   Alt-R regular expression   Alt-X hex bytes");
        add("  Hex bytes: '4f 4b' or '4f4b' finds 'OK' in the normal view and '4F 4B' in the hex dump;");
        add("  non-text bytes are found as shown (\\x01). Alt-L lists every match; Enter jumps to it.");
        add("  PgUp/PgDn scroll. Esc closes the bar and stays where you are (Esc again: bottom).");
        add("");
        add("## Bookmarks");
        add("  PFX M marks a line: the newest one, the line at the bottom when scrolled back, or the");
        add("  selected match while searching (Alt-M in the search bar). Marked lines show a diamond and a");
        add("  tinted background. PFX [ and PFX ] jump to the previous / next mark and keep the full-screen");
        add("  view open: Up/Down/PgUp/PgDn move, [ ] or n p next/previous, m toggles a mark on the");
        add("  highlighted line, l the list, Esc back. PFX B lists all marks (Enter go, d delete).");
        add("  :mark [label]  :mark next|prev|list|clear.  Marks are kept while their lines are in memory.");
        add("");
        add("## Split view (PFX v)");
        add("  Each line on the left, its received bytes in hex on the right (CR LF included), on the");
        add("  same rows, so both sides scroll together. Useful for protocols that mix text and binary.");
        add("  Colors on the hex side: grey text, dark grey CR/LF, yellow control bytes, magenta ESC,");
        add("  blue bytes from 0x80. Works with search, filters and replay. In raw mode keys still go to the");
        add("  board and Shift+PgUp/PgDn/Up/Down scroll; in input-line mode PgUp/PgDn scroll. :split on|off.");
        add("");
        add("## Filters");
        add("  Show only lines matching a regular expression, or hide lines matching one. Only the");
        add("  display changes: the log, triggers and sharing still get everything.");
        add("    :filter error|warn     only these     :hide heartbeat     drop these     :filter off");
        add("  Lowercase patterns ignore case; with a capital letter they match case. Also in menu > Display.");
        add("");
        add("## Triggers: act when the board prints something");
        add("  :trigger add Hit any key => \\r          send Enter when the text appears (prompt included)");
        add("  :trigger add login: => root\\r            log in");
        add("  :trigger add Kernel panic => note: PANIC  highlighted message and a beep");
        add("  :trigger add ^Ready => :log on            run an autocom command");
        add("  :trigger add DONE => !./next-step.sh      run a program");
        add("  :trigger list | on | off | del N | reset | clear     :save keeps them in the profile.");
        add("  In the settings file: [[triggers]] pattern, send | command | shell, note, bell, once,");
        add("  cooldown (s, default 0.5), delay_ms, enabled. Each trigger fires once per line.");
        add("");
        add("## Sending files and replaying logs");
        add("  PFX f / :sendfile FILE  sends a text file line by line, each line ending with Enter's bytes.");
        add("    For boards that drop characters set pauses: :delay 2 20 or menu > Input. Paste uses them too.");
        add("  PFX X / :xmodem FILE  XMODEM send (CRC or checksum, as the receiver asks; :xmodem1k for 1K");
        add("    blocks). Start the receiver on the board first (e.g. 'loadx'), then send. Progress in the");
        add("    status bar; received bytes go to the transfer, not the screen, while it runs.");
        add("  Replay: start a log with raw bytes (--log-raw or menu > Log), then later");
        add("    autocom --replay autocom_....log.raw [--speed 4]   plays it with the recorded timing");
        add("    (needs the .raw.time file next to it). --speed 0 = as fast as possible. PFX p pauses.");
        add("    Search, filters, hex view and triggers work on a replay like on a live port.");
        add("");
        add("## Sharing the port with other programs");
        add("  autocom keeps the port open and shows everything; other programs connect to it.");
        add("  They receive what the board sends, and what they send goes to the board.");
        add("  Your own typing always goes first. Menu > Share, or :tcp / :pty, or on start:");
        add("    autocom --tcp 7777            TCP on this computer: nc 127.0.0.1 7777, a script, ...");
        add("    autocom --tcp :7777           TCP from other computers too (check your firewall)");
        add("    autocom --pty                 virtual port /tmp/ttyAUTOCOM (Linux, macOS)");
        add("  The virtual port behaves like a serial port: a flasher or Python script opens");
        add("  /tmp/ttyAUTOCOM instead of the real device. Its baud setting does not matter.");
        add("  Read-only for others: menu > Others may send > Off (or --share-read-only).");
        add("  Their data is shown like local echo; turn it off with menu > Show what they send.");
        add("  Put tcp = \"7777\" or pty = \"/tmp/ttyAUTOCOM\" under [share] in a profile to start it always.");
        add("");
        add("## Port in use by another program");
        add("  autocom shows who has it (program, pid, user, command): k ends it, K at once, then it");
        add("  connects. :who (menu Actions) or autocom --who PORT shows them any time. The port");
        add("  chooser marks ports in use. Windows only names autocom background sessions.");
        add("  Sniff (Linux, USB adapters): s in that list or the port chooser, :sniff, or");
        add("  autocom --sniff PORT shows the traffic while the other program keeps the port:");
        add("  the device's data as usual, the program's data as » lines. Read only; :sniff off.");
        add("  Needs: sudo modprobe usbmon, and root or read access to /dev/usbmonN.");
        add("");
        add("## Background sessions: keep running when the window closes");
        add("  autocom -S /dev/ttyUSB0       start in the background and show it here");
        add("  Close the tab or press PFX D: autocom keeps the port open, receives, logs, runs triggers.");
        add("  autocom -A                    show it again, exactly as it was (same screen, history,");
        add("                                bookmarks, settings). autocom -A NAME picks one by name.");
        add("  autocom --sessions            list them;  autocom --kill NAME  ends one.");
        add("  The name comes from the port (ttyUSB0) or -S=NAME. Running autocom -S again with the");
        add("  same port shows the running one. [session] background = true makes it the default.");
        add("");
        add("## Panes: several ports in one window");
        add("  autocom /dev/ttyUSB0 /dev/ttyUSB1   one pane per port, side by side (or --panes).");
        add("  Mouse: click a pane to type into it, drag a border to resize, buttons on the top bar");
        add("  (split, close, zoom), wheel to scroll, drag over text to copy it.");
        add("  Keys: Alt+arrows go to the pane on that side, Alt+\\ and Alt+- split (the new pane");
        add("  asks for its port), Alt+z zoom, Alt+x close, Alt+? help. Each pane is a full autocom.");
        add("  From a normal window: Ctrl-T | (right) or Ctrl-T \" (below), or :pane / :pane down.");
        add("  autocom -S --panes ... runs the whole set in the background.");
        add("");
        add("## Mouse, clipboard, window title, history");
        add("  In the full-screen view (input line, menus, split view, search) the wheel scrolls and");
        add("  dragging selects text and copies it to the clipboard. Hold Shift to use the terminal's");
        add("  own selection instead. Menu > Input > Mouse turns it off.");
        add("  The window title shows the port and baud (menu > Display > Window title).");
        add("  Lines that leave the memory scrollback go to a history file, so scrolling, search and");
        add("  PFX w reach back to the start of the session. The file is removed when autocom ends.");
        add("");
        add("## Common situations");
        add("  Board switches speed (bootloader 115200, application 460800):");
        add("    leave autobaud on and put both speeds in the scan list (menu > Scan list).");
        add("    If the firmware prints a fixed line just before switching, add it as a marker");
        add("    (menu > Baud markers, e.g. 'Rebooting => 115200'); then no byte is lost.");
        add("  Garbage on screen and autobaud does not fix it: the data may be binary.");
        add("    Press PFX a to stop autobaud, then set the baud with PFX + / - or :baud.");
        add("  Port unplugged: autocom waits and reconnects by itself when it comes back.");
        add("  Several boards: save one profile per board (menu > Save as), open with -p NAME");
        add("    or from menu > Active profile.");
        add("  Need the data later: PFX l starts a log. The log matches the screen, without colors.");
        add("  Enter does nothing / double lines: change what Enter sends with PFX n.");
        add("");
        add("## Your shortcuts");
        if self.bindings.is_empty() {
            add("  None yet. Add them to the settings file, for example:");
            add("    [[keys]]");
            add("    key = \"F5\"                 # also alt-r, ctrl-g, \"prefix 1\" (PFX then 1)");
            add("    send = \"reboot\\r\"          # text for the board; \\r \\n \\t \\xNN work");
            add("    [[keys]]");
            add("    key = \"F6\"");
            add("    command = \":baud 115200\"    # an autocom command");
            add("    [[keys]]");
            add("    key = \"prefix 9\"");
            add("    shell = \"./flash.sh\"        # a program on this computer; its output is shown");
        } else {
            for (bk, kb) in &self.bindings {
                let key = match bk {
                    keys::BindKey::Prefix(c) => format!("PFX {c}"),
                    keys::BindKey::Direct(..) => kb.key.clone(),
                };
                let what = if !kb.send.is_empty() {
                    format!("send \"{}\"", kb.send)
                } else if !kb.command.is_empty() {
                    kb.command.clone()
                } else {
                    format!("run: {}", kb.shell)
                };
                let note = if kb.note.is_empty() { String::new() } else { format!("  ({})", kb.note) };
                add(&format!("  {key:<12} {what}{note}"));
            }
        }
        add("");
        add(&format!("## autocom {}", env!("CARGO_PKG_VERSION")));
        let prof = self.target_profile().map(|p| p.display().to_string()).unwrap_or_default();
        add(&format!("  Settings file: {prof}"));
        v
    }

    fn draw(&mut self) {
        self.last_draw = Instant::now();
        self.tui_dirty = false;
        // Keep the view still while scrolled back and new lines come in.
        if (self.scroll > 0 || self.paused_from.is_some() || self.browse.is_some()) && self.screen.pushed > self.last_pushed {
            let first = self.screen.first_abs();
            let from = self.last_pushed.max(first);
            let new = (from..self.screen.pushed).filter(|a| !self.filter.active() || self.filter.pass(&self.screen.plain_abs(*a))).count();
            self.scroll = (self.scroll + new).min(self.screen.len());
        }
        self.last_pushed = self.screen.pushed;
        if self.find_open {
            self.find_scan_new();
        }
        let find_bar = if self.find_open { Some(self.find_bar_info()) } else { None };
        let find_list = match &self.overlay {
            Some(Overlay::FindList { sel }) => {
                let h = (terminal::size().map(|(_, h)| h as usize).unwrap_or(24)).saturating_sub(10).max(3);
                Some(self.find_list_rows(*sel, h))
            }
            _ => None,
        };
        let find_title = format!("{} matches for \"{}\"{}", self.find.hits.len(), self.find.q.text, if self.find.q.flags().is_empty() { String::new() } else { format!(" [{}]", self.find.q.flags()) });
        let info = if matches!(self.overlay, Some(Overlay::Info)) { Some(self.info_lines()) } else { None };
        let info_scroll = self.info_scroll;
        let mut info_max = 0usize;
        let status = self.status();
        let help = if matches!(self.overlay, Some(Overlay::Help)) { Some(self.help_lines()) } else { None };
        let help_scroll = self.help_scroll;
        let mut help_max = 0usize;
        let profiles = match &self.overlay {
            Some(Overlay::Profiles { sel, items, msg }) => {
                let cur = self.target_profile();
                let mut rows: Vec<MenuRow> = items
                    .iter()
                    .map(|p| MenuRow {
                        label: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                        value: format!("{}{}", p.display(), if Some(p) == cur.as_ref() { "  (active)" } else { "" }),
                        section: false,
                    })
                    .collect();
                if rows.is_empty() {
                    rows.push(MenuRow { label: "No profiles yet: use \"Save as\" in the menu.".into(), value: String::new(), section: true });
                }
                Some((rows, *sel, msg.clone()))
            }
            _ => None,
        };
        let menu_view = match &self.overlay {
            Some(Overlay::Menu(m)) => Some(self.menu_view(m)),
            _ => None,
        };
        let wrap_on = self.rend.cfg.wrap;
        let browse = self.browse;
        let mark_lines: Vec<u64> = self.marks.iter().map(|m| m.line).collect();
        let marks_view = match &self.overlay {
            Some(Overlay::Marks { sel }) => Some((self.marks_rows(), *sel)),
            _ => None,
        };
        let busy_view = match &self.overlay {
            Some(Overlay::Busy(b)) => Some((format!("In use: {}", b.port), Self::busy_rows(b), b.sel, b.msg.clone())),
            _ => None,
        };
        let show_input = self.mode == ScreenMode::Tui;
        let scroll = self.scroll;
        let Some(term) = self.tui.as_mut() else { return };
        let screen = &self.screen;
        let input = &self.input;
        let overlay = &self.overlay;
        let filter = &self.filter;
        let find = &self.find;
        let find_open = self.find_open;
        let split = self.rend.cfg.split;
        let sel = self.sel;
        let mut frame = None;
        let _ = term.draw(|f| {
            let view = tui::View {
                filter: filter.active().then_some(filter),
                hl: if find_open { find.re.as_ref() } else { None },
                current: if find_open { find.cur.and_then(|c| find.hits.get(c).copied()) } else { None },
                split,
                wrap: wrap_on,
                marks: &mark_lines,
                cursor: browse,
            };
            let bar = find_bar.as_ref().map(|(info, err)| tui::SearchBar { input: &find.input, info: info.clone(), error: *err });
            tui::draw_main(f, screen, scroll, &status, if show_input { Some(input) } else { None }, &view, bar.as_ref());
            if let Some((rows, sel)) = &find_list {
                tui::draw_list_popup_ex(f, &find_title, rows, *sel, None, "↑↓ PgUp PgDn select  Enter go to line  Esc back", None, 0, 8);
            }
            if let Some((title, rows, sel, msg)) = &busy_view {
                tui::draw_list_popup_ex(f, title, rows, *sel, None, Self::busy_footer(), msg.as_deref(), 0, 18);
            }
            if let Some((rows, sel)) = &marks_view {
                tui::draw_list_popup_ex(f, "Bookmarks", rows, *sel, None, "↑↓ select  Enter go  d delete  D delete all  Esc back", None, 0, 8);
            }
            if let Some(lines) = &info {
                info_max = tui::draw_text_popup(f, "Session info (live)", lines, info_scroll);
            }
            if let Some(Overlay::Prompt { input }) = overlay {
                let text = input.text();
                let rows = vec![
                    MenuRow { label: ":".into(), value: String::new(), section: false },
                    MenuRow { label: "e.g. find boot   filter err|warn   hide heartbeat   sendfile cmds.txt".into(), value: String::new(), section: true },
                    MenuRow { label: "     xmodem fw.bin   trigger add login: => root\\r   write   reset   baud 115200".into(), value: String::new(), section: true },
                ];
                tui::draw_list_popup_ex(f, "Command", &rows, 0, Some((text.as_str(), input.cursor)), "Enter run  Tab complete file  ↑↓ history  Esc cancel  (Ctrl-T ? lists all)", None, 86, 0);
            }
            if let Some(Overlay::Picker(p)) = overlay {
                p.draw(f);
            }
            if let Some((rows, sel, msg)) = &profiles {
                tui::draw_list_popup(f, "Open profile", rows, *sel, None, "↑↓ select  Enter open  Esc back", msg.as_deref());
            }
            if let Some(h) = &help {
                help_max = tui::draw_text_popup(f, "Help", h, help_scroll);
            }
            if let Some(mv) = &menu_view {
                tui::draw_list_popup(f, &mv.title, &mv.rows, mv.sel, mv.edit.as_ref().map(|(b, c)| (b.as_str(), *c)), &mv.footer, mv.msg.as_deref());
            }
            frame = Some(f.buffer_mut().clone());
            if let Some(s) = &sel {
                term::paint_selection(f.buffer_mut(), s);
            }
        });
        self.frame = frame;
        self.help_max = help_max;
        if info.is_some() {
            self.info_scroll = self.info_scroll.min(info_max);
        }
    }

    fn menu_view(&self, m: &Menu) -> MenuView {
        if let Some(me) = &m.markers {
            let mut rows: Vec<MenuRow> = self
                .det
                .cfg
                .markers
                .iter()
                .enumerate()
                .map(|(i, mk)| MenuRow { label: format!("marker {}", i + 1), value: format!("{}  =>  {}", mk.pattern, mk.baud), section: false })
                .collect();
            rows.push(MenuRow { label: "+ add marker".into(), value: "regex => baud".into(), section: false });
            return MenuView {
                title: "Baud markers: when the text matches, switch baud".into(),
                rows,
                sel: me.sel,
                edit: me.edit.clone(),
                footer: "Enter edit  a add  d delete  Esc back   format: RESTARTING => 115200".into(),
                msg: m.msg.clone(),
            };
        }
        let rows = MENU.iter().map(|it| MenuRow { label: it.label().into(), value: if it.section() { String::new() } else { self.menu_value(*it) }, section: it.section() }).collect();
        MenuView {
            title: "autocom settings".into(),
            rows,
            sel: m.sel,
            edit: m.edit.clone(),
            footer: "↑↓ select  ←→/Space change  Enter edit  s save profile  Esc close".into(),
            msg: m.msg.clone(),
        }
    }
}

struct MenuView {
    title: String,
    rows: Vec<MenuRow>,
    sel: usize,
    edit: Option<(String, usize)>,
    footer: String,
    msg: Option<String>,
}

fn compile_bindings(v: &[config::KeyBinding]) -> Vec<(keys::BindKey, config::KeyBinding)> {
    v.iter().filter_map(|b| keys::parse_binding_key(&b.key).ok().map(|k| (k, b.clone()))).collect()
}

fn step_sel(sel: usize, dir: i32) -> usize {
    let n = MENU.len() as i32;
    let mut i = sel as i32;
    loop {
        i += dir;
        if i < 0 || i >= n {
            return sel;
        }
        if !MENU[i as usize].section() {
            return i as usize;
        }
    }
}

enum EditResult {
    Continue,
    Commit,
    Cancel,
}

fn edit_key(buf: &mut String, cur: &mut usize, k: &KeyEvent) -> EditResult {
    let mut chars: Vec<char> = buf.chars().collect();
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    match k.code {
        KeyCode::Enter => return EditResult::Commit,
        KeyCode::Esc => return EditResult::Cancel,
        KeyCode::Char('u') if ctrl => {
            chars.drain(..*cur);
            *cur = 0;
        }
        KeyCode::Char(_) if ctrl => {}
        KeyCode::Char(c) => {
            chars.insert(*cur, c);
            *cur += 1;
        }
        KeyCode::Backspace => {
            if *cur > 0 {
                *cur -= 1;
                chars.remove(*cur);
            }
        }
        KeyCode::Delete => {
            if *cur < chars.len() {
                chars.remove(*cur);
            }
        }
        KeyCode::Left => *cur = cur.saturating_sub(1),
        KeyCode::Right => *cur = (*cur + 1).min(chars.len()),
        KeyCode::Home => *cur = 0,
        KeyCode::End => *cur = chars.len(),
        _ => {}
    }
    *buf = chars.into_iter().collect();
    EditResult::Continue
}

pub fn parse_marker(s: &str) -> Result<Marker, String> {
    let (pat, baud) = s.rsplit_once("=>").ok_or("format: REGEX => BAUD")?;
    let pat = pat.trim();
    let baud: u32 = baud.trim().parse().map_err(|_| format!("not a baud rate: {}", baud.trim()))?;
    if pat.is_empty() || baud == 0 {
        return Err("format: REGEX => BAUD".into());
    }
    regex::bytes::Regex::new(pat).map_err(|e| format!("bad regex: {e}"))?;
    Ok(Marker { pattern: pat.to_string(), baud })
}

/// First letter upper case, for notices.
fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn human(n: u64) -> String {
    if n < 10_000 {
        format!("{n}")
    } else if n < 10_000_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        format!("{:.1}M", n as f64 / 1e6)
    }
}

fn baud_memory_path() -> Option<PathBuf> {
    config::state_dir().map(|d| d.join("bauds.toml"))
}

fn load_baud_memory() -> HashMap<String, Vec<u32>> {
    baud_memory_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
}

fn save_baud_memory(m: &HashMap<String, Vec<u32>>) {
    if let Some(p) = baud_memory_path() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = toml::to_string(m) {
            let _ = std::fs::write(p, s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(cfg: Config, profile: PathBuf) -> App {
        let (hi, _hi_rx) = crossbeam_channel::unbounded();
        let (lo, _lo_rx) = crossbeam_channel::unbounded();
        let (ev, _ev_rx) = crossbeam_channel::unbounded();
        std::mem::forget((_hi_rx, _lo_rx, _ev_rx));
        App::new(cfg, Some(profile), PortHandle { hi, lo }, None, None, ev)
    }

    /// Every setting in the menu, changed, saved and loaded again, comes back the same.
    #[test]
    fn menu_settings_survive_save_and_restart() {
        let dir = std::env::temp_dir().join(format!("autocom-roundtrip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let profile = dir.join("config.toml");
        let mut cfg = Config::default();
        cfg.log.dir = dir.display().to_string();
        cfg.triggers.push(config::TriggerCfg { pattern: "login:".into(), send: "root\\r".into(), ..Default::default() });
        config::save(&cfg, &profile).unwrap();
        let mut a = app(cfg, profile.clone());
        let skip = |it: MI| matches!(it, MI::Mode | MI::DiskHistory | MI::Autoscroll | MI::Log | MI::Profile | MI::Save | MI::SaveAs | MI::ShareTcp | MI::SharePty | MI::Port);
        for &it in MENU {
            if it.section() || it.action() || skip(it) {
                continue;
            }
            a.menu_change(it, 1);
        }
        let edits: &[(MI, &str)] = &[(MI::Scan, "9600,57600"), (MI::TsFmt, "%H:%M"), (MI::ShowOnly, "err"), (MI::Hide, "hb"), (MI::CharDelay, "3"), (MI::LineDelay, "7"), (MI::SilenceThr, "4.5"), (MI::TimingGap, "7"), (MI::Baud, "57600")];
        for (it, v) in edits {
            a.menu_commit(*it, v).unwrap();
        }
        a.toggle_log();
        assert!(a.logger.active());
        let before: Vec<(MI, String)> = MENU.iter().filter(|it| !it.section() && !it.action() && !skip(**it)).map(|it| (*it, a.menu_value(*it))).collect();
        config::save(&a.current_config(), &profile).unwrap();
        a.logger.stop();
        let loaded = config::load(&profile).unwrap();
        assert!(loaded.log.enabled, "logging on is saved");
        let b = app(loaded, profile);
        for (it, v) in before {
            assert_eq!(b.menu_value(it), v, "{} not kept after save and restart", it.label());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
