//! Settings and board profiles (TOML).
//!
//! Every field has a default, so a profile only needs the lines that differ.
//! Lookup order: `--profile <name|path>`, else `<config dir>/autocom/config.toml` if it exists.
//! A profile name `myboard` resolves to `<config dir>/autocom/profiles/myboard.toml`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Port: a path (`/dev/ttyUSB0`, `/dev/serial/by-id/...`, `COM5`), `auto`,
    /// `VID:PID` (`0403:6001`), `VID:PID:SERIAL`, or a word matched against port names.
    pub port: String,
    pub baud: u32,
    pub data_bits: u8,
    /// none | even | odd
    pub parity: String,
    pub stop_bits: u8,
    /// none | hardware | software
    pub flow: String,
    /// DTR and RTS lines when the port opens
    pub dtr: bool,
    pub rts: bool,
    pub autobaud: AutobaudCfg,
    pub display: DisplayCfg,
    pub input: InputCfg,
    pub log: LogCfg,
    pub reconnect: ReconnectCfg,
    /// Show the port list at start when no port is given on the command line.
    pub ask_port: bool,
    pub share: ShareCfg,
    pub theme: ThemeCfg,
    /// Your own shortcuts: a key sends text, runs an autocom command, or runs a program.
    pub keys: Vec<KeyBinding>,
    /// Triggers switched on (Ctrl-T menu, :trigger on|off)
    pub triggers_enabled: bool,
    /// Actions run when the device prints matching text.
    pub triggers: Vec<TriggerCfg>,
    pub session: SessionCfg,
}

/// Background sessions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct SessionCfg {
    /// Always run in a background session (as with -S): closing the window keeps autocom running.
    pub background: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            port: "auto".into(),
            baud: 115200,
            data_bits: 8,
            parity: "none".into(),
            stop_bits: 1,
            flow: "none".into(),
            dtr: true,
            rts: true,
            autobaud: AutobaudCfg::default(),
            display: DisplayCfg::default(),
            input: InputCfg::default(),
            log: LogCfg::default(),
            reconnect: ReconnectCfg::default(),
            ask_port: true,
            share: ShareCfg::default(),
            theme: ThemeCfg::default(),
            keys: Vec::new(),
            triggers_enabled: true,
            triggers: Vec::new(),
            session: SessionCfg::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    /// Regular expression matched against received text.
    pub pattern: String,
    /// Baud to switch to right after the match.
    pub baud: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutobaudCfg {
    pub enabled: bool,
    /// Bauds this board uses, tried first (after the guess and the bauds that worked before).
    pub scan: Vec<u32>,
    /// After `scan`, also try the common wide list (9600 … 3000000).
    pub wide_scan: bool,
    /// Bytes judged together while locked.
    pub window: usize,
    /// Share of text bytes under which a window counts as garbage (0..1).
    pub threshold: f64,
    /// Garbage windows in a row before scanning starts.
    pub bad_windows: u32,
    /// Max time to listen on one candidate baud, ms.
    pub probe_ms: u64,
    /// String markers: when seen, switch baud at once.
    pub markers: Vec<Marker>,
}

impl Default for AutobaudCfg {
    fn default() -> Self {
        AutobaudCfg {
            enabled: true,
            scan: vec![115200, 460800, 230400],
            wide_scan: true,
            window: 48,
            threshold: 0.85,
            bad_windows: 2,
            probe_ms: 120,
            markers: vec![],
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TsMode {
    Off,
    /// Local wall clock, HH:MM:SS.mmm
    Time,
    /// Local date and time, YYYY-MM-DD HH:MM:SS.mmm
    Datetime,
    /// Seconds since autocom started
    Relative,
    /// Seconds since the previous line started
    Delta,
}

impl TsMode {
    pub const ALL: [TsMode; 5] = [TsMode::Off, TsMode::Time, TsMode::Datetime, TsMode::Relative, TsMode::Delta];
    pub fn name(self) -> &'static str {
        match self {
            TsMode::Off => "off",
            TsMode::Time => "time",
            TsMode::Datetime => "datetime",
            TsMode::Relative => "relative",
            TsMode::Delta => "delta",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HexMode {
    /// Text
    Off,
    /// 16 bytes per row, hex left, ASCII right
    Dump,
    /// Text, but CR/LF/control bytes shown as \r \n \xNN
    Escaped,
}

impl HexMode {
    pub const ALL: [HexMode; 3] = [HexMode::Off, HexMode::Dump, HexMode::Escaped];
    pub fn name(self) -> &'static str {
        match self {
            HexMode::Off => "off",
            HexMode::Dump => "dump",
            HexMode::Escaped => "escaped",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    /// Highlight rules and the device's own ANSI colors
    All,
    /// Highlight rules only (device colors removed)
    Rules,
    /// Device colors only
    Device,
    /// No colors at all
    Off,
}

impl ColorMode {
    pub const ALL: [ColorMode; 4] = [ColorMode::All, ColorMode::Rules, ColorMode::Device, ColorMode::Off];
    pub fn name(self) -> &'static str {
        match self {
            ColorMode::All => "all",
            ColorMode::Rules => "rules",
            ColorMode::Device => "device",
            ColorMode::Off => "off",
        }
    }
    pub fn rules(self) -> bool {
        matches!(self, ColorMode::All | ColorMode::Rules)
    }
    pub fn device(self) -> bool {
        matches!(self, ColorMode::All | ColorMode::Device)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CrMode {
    /// CR LF and LF end a line; a lone CR returns to the line start (progress bars)
    Return,
    /// Any CR ends a line (LF right after it is ignored)
    Newline,
    /// CR is dropped
    Ignore,
}

impl CrMode {
    pub const ALL: [CrMode; 3] = [CrMode::Return, CrMode::Newline, CrMode::Ignore];
    pub fn name(self) -> &'static str {
        match self {
            CrMode::Return => "return",
            CrMode::Newline => "newline",
            CrMode::Ignore => "ignore",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScreenMode {
    /// Keys go straight to the port
    Raw,
    /// Output pane above, line input below
    Tui,
}

impl ScreenMode {
    pub const ALL: [ScreenMode; 2] = [ScreenMode::Raw, ScreenMode::Tui];
    pub fn name(self) -> &'static str {
        match self {
            ScreenMode::Raw => "raw",
            ScreenMode::Tui => "tui",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Regular expression
    pub pattern: String,
    /// e.g. "red", "bold yellow", "bright-cyan", "black on-red"
    pub color: String,
    /// Color the whole line instead of the match only
    #[serde(default)]
    pub line: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DisplayCfg {
    pub mode: ScreenMode,
    pub timestamp: TsMode,
    /// strftime format overriding the timestamp mode's default (time/datetime modes)
    pub timestamp_format: String,
    pub silence: bool,
    /// Seconds without data before a silence line is shown
    pub silence_threshold: f64,
    /// Also show silence in the middle of a line (e.g. while a prompt waits)
    pub silence_midline: bool,
    pub hex: HexMode,
    pub color: ColorMode,
    pub rx_cr: CrMode,
    /// Hold an unfinished line this long before printing it (lets whole lines get colored). 0 = print at once.
    pub flush_ms: u64,
    /// Lines kept in memory for scrolling back and searching
    pub scrollback: usize,
    /// Show only lines matching this regular expression ("" = all). Display only, logs keep everything.
    pub show_only: String,
    /// Hide lines matching this regular expression ("" = none). Display only.
    pub hide: String,
    /// Split view: text on the left, the same lines' bytes in hex on the right
    pub split: bool,
    /// Wrap long lines in the full-screen view (off: cut them at the edge)
    pub wrap: bool,
    /// Timing view: each line ends with its length in bytes and how long it took to arrive,
    /// and pauses inside a line are shown where they happened
    pub timing: bool,
    /// Pauses inside a line at least this long are shown in the timing view (ms)
    pub timing_gap_ms: f64,
    /// Set the terminal window or tab title to the port and baud
    pub title: bool,
    /// Keep lines that leave the in-memory scrollback in a file, so scrolling and search reach
    /// back to the start of the session
    pub disk_history: bool,
    pub rules: Vec<Rule>,
}

impl Default for DisplayCfg {
    fn default() -> Self {
        DisplayCfg {
            mode: ScreenMode::Raw,
            timestamp: TsMode::Time,
            timestamp_format: String::new(),
            silence: true,
            silence_threshold: 2.0,
            silence_midline: false,
            hex: HexMode::Off,
            color: ColorMode::All,
            rx_cr: CrMode::Return,
            flush_ms: 8,
            scrollback: 200_000,
            show_only: String::new(),
            hide: String::new(),
            split: false,
            wrap: true,
            timing: false,
            timing_gap_ms: 2.0,
            title: true,
            disk_history: true,
            rules: default_rules(),
        }
    }
}

pub fn default_rules() -> Vec<Rule> {
    vec![
        Rule { pattern: r"(?i)\b(error|err|fail(ed|ure)?|fatal|panic|assert(ion)?|fault)\b".into(), color: "bold bright-red".into(), line: false },
        Rule { pattern: r"(?i)\b(warn(ing)?|timeout|retry)\b".into(), color: "bright-yellow".into(), line: false },
        Rule { pattern: r"(?i)\b(ok|success|done|pass(ed)?)\b".into(), color: "bright-green".into(), line: false },
        Rule { pattern: r"^\s*\[[A-Za-z0-9_ .-]{1,16}\]".into(), color: "bright-cyan".into(), line: false },
    ]
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EnterMode {
    Cr,
    Lf,
    Crlf,
}

impl EnterMode {
    pub const ALL: [EnterMode; 3] = [EnterMode::Cr, EnterMode::Lf, EnterMode::Crlf];
    pub fn name(self) -> &'static str {
        match self {
            EnterMode::Cr => "cr",
            EnterMode::Lf => "lf",
            EnterMode::Crlf => "crlf",
        }
    }
    pub fn bytes(self) -> &'static [u8] {
        match self {
            EnterMode::Cr => b"\r",
            EnterMode::Lf => b"\n",
            EnterMode::Crlf => b"\r\n",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackspaceMode {
    /// 0x7F
    Del,
    /// 0x08
    Bs,
}

impl BackspaceMode {
    pub const ALL: [BackspaceMode; 2] = [BackspaceMode::Del, BackspaceMode::Bs];
    pub fn name(self) -> &'static str {
        match self {
            BackspaceMode::Del => "del",
            BackspaceMode::Bs => "bs",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InputCfg {
    pub enter: EnterMode,
    pub backspace: BackspaceMode,
    pub local_echo: bool,
    /// Command prefix key: ctrl-t (default), ctrl-a, ctrl-b ...
    pub prefix: String,
    /// Lines kept in the TUI input history
    pub history: usize,
    /// Pause after each character when sending a file or pasting (ms, 0 = none)
    pub char_delay_ms: u64,
    /// Pause after each line when sending a file or pasting (ms, 0 = none)
    pub line_delay_ms: u64,
    /// Line pulsed by Ctrl-T R to reset the board: dtr, rts or both
    pub reset_line: String,
    /// Length of the reset pulse (ms)
    pub reset_ms: u64,
    /// Mouse in the full-screen view: wheel scrolls, dragging selects and copies to the clipboard
    pub mouse: bool,
}

impl Default for InputCfg {
    fn default() -> Self {
        InputCfg {
            enter: EnterMode::Cr,
            backspace: BackspaceMode::Del,
            local_echo: false,
            prefix: "ctrl-t".into(),
            history: 500,
            char_delay_ms: 0,
            line_delay_ms: 0,
            reset_line: "dtr".into(),
            reset_ms: 100,
            mouse: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogCfg {
    pub enabled: bool,
    pub dir: String,
    /// strftime pattern for the file name; the raw log gets `.raw` added
    pub file: String,
    /// Also write the received bytes untouched
    pub raw: bool,
}

impl Default for LogCfg {
    fn default() -> Self {
        LogCfg { enabled: false, dir: ".".into(), file: "autocom_%Y%m%d_%H%M%S.log".into(), raw: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReconnectCfg {
    pub enabled: bool,
    /// Retry period, ms
    pub interval_ms: u64,
    /// Baud to use after the port comes back (0 = keep the current one)
    pub baud: u32,
}

impl Default for ReconnectCfg {
    fn default() -> Self {
        ReconnectCfg { enabled: true, interval_ms: 300, baud: 0 }
    }
}

/// Let other programs use the port while autocom shows everything.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ShareCfg {
    /// TCP server: "" = off, "7777" = this computer only (127.0.0.1:7777), ":7777" = all networks,
    /// or "address:port".
    pub tcp: String,
    /// Virtual serial port (Linux, macOS): "" = off, or the link to create, e.g. "/tmp/ttyAUTOCOM".
    pub pty: String,
    /// Other programs may send to the device. Off = they only receive.
    pub allow_write: bool,
    /// Show what other programs send, like local echo.
    pub show_tx: bool,
}

impl Default for ShareCfg {
    fn default() -> Self {
        ShareCfg { tcp: String::new(), pty: String::new(), allow_write: true, show_tx: true }
    }
}

/// Colors for autocom's own text. Same color words as the highlight rules:
/// black red green yellow blue magenta cyan white gray, bright-<color>, on-<color>, bold, dim, italic, underline.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeCfg {
    /// The start line with the version
    pub banner: String,
    /// "[autocom] ..." notices
    pub notice: String,
    /// Errors and disconnects
    pub error: String,
    /// "[AUTOBAUD: N] ----" lines
    pub autobaud: String,
    /// Timestamps in front of lines
    pub timestamp: String,
    /// "---- silence ----" lines
    pub silence: String,
    /// What another program sends, when sniffing ("» ..." lines)
    pub sent: String,
    /// Borders, selection and the name tag in the full-screen views
    pub accent: String,
}

impl Default for ThemeCfg {
    fn default() -> Self {
        ThemeCfg {
            banner: "bold bright-green".into(),
            notice: "bright-cyan".into(),
            error: "bold bright-red".into(),
            autobaud: "bold bright-yellow".into(),
            timestamp: "bright-blue".into(),
            silence: "bright-magenta".into(),
            sent: "yellow".into(),
            accent: "bright-cyan".into(),
        }
    }
}

/// A shortcut. Give `key` and exactly one of `send`, `command`, `shell`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct KeyBinding {
    /// "F5", "alt-r", "ctrl-g", or "prefix 1" (Ctrl-T then 1)
    pub key: String,
    /// Text sent to the port. Escapes: \r \n \t \xNN \\
    pub send: String,
    /// An autocom command, as typed on the input line: ":baud 115200"
    pub command: String,
    /// A program run on this computer (sh -c / cmd /C); its output is shown
    pub shell: String,
    /// Shown in the help next to the key
    pub note: String,
}

/// When the device prints text matching `pattern`, do something. Give `pattern` and at least one of
/// `send`, `command`, `shell`, `note`, `bell`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TriggerCfg {
    /// Regular expression matched against each received line (colors removed). Also checked while a line
    /// is still coming in, so prompts without a newline work.
    pub pattern: String,
    /// Text sent to the device. Escapes: \r \n \t \e \xNN \\
    pub send: String,
    /// An autocom command: ":baud 115200", ":log on"
    pub command: String,
    /// A program run on this computer; its output is shown
    pub shell: String,
    /// A message shown in the terminal (highlighted)
    pub note: String,
    /// Ring the terminal bell
    pub bell: bool,
    /// Fire only the first time, until autocom restarts or :trigger reset
    pub once: bool,
    /// Do not fire again within this many seconds
    pub cooldown: f64,
    /// Wait this long before running the action (ms)
    pub delay_ms: u64,
    pub enabled: bool,
}

impl Default for TriggerCfg {
    fn default() -> Self {
        TriggerCfg {
            pattern: String::new(),
            send: String::new(),
            command: String::new(),
            shell: String::new(),
            note: String::new(),
            bell: false,
            once: false,
            cooldown: 0.5,
            delay_ms: 0,
            enabled: true,
        }
    }
}

/// `<config dir>/autocom`: $XDG_CONFIG_HOME or ~/.config on Unix, %APPDATA% on Windows.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("autocom"))
    }
    #[cfg(not(windows))]
    {
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()) {
            return Some(PathBuf::from(x).join("autocom"));
        }
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("autocom"))
    }
}

/// `<state dir>/autocom`: remembered bauds per port.
pub fn state_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("autocom"))
    }
    #[cfg(not(windows))]
    {
        if let Some(x) = std::env::var_os("XDG_STATE_HOME").filter(|x| !x.is_empty()) {
            return Some(PathBuf::from(x).join("autocom"));
        }
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state").join("autocom"))
    }
}

/// Name of a settings file kept next to where autocom is started (portable use).
pub const LOCAL_FILE: &str = "autocom.toml";

/// The default settings file: `./autocom.toml` if it exists, else `<config dir>/autocom/config.toml`.
pub fn default_path() -> Option<PathBuf> {
    let local = Path::new(LOCAL_FILE);
    if local.exists() {
        return Some(local.to_path_buf());
    }
    config_dir().map(|d| d.join("config.toml"))
}

/// Profiles that can be opened from the menu: the default file, ./autocom.toml, and profiles/*.toml.
pub fn list_profiles() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = config_dir() {
        let c = d.join("config.toml");
        if c.exists() {
            v.push(c);
        }
        if let Ok(rd) = std::fs::read_dir(d.join("profiles")) {
            let mut ps: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "toml")).collect();
            ps.sort();
            v.extend(ps);
        }
    }
    let local = Path::new(LOCAL_FILE);
    if local.exists() {
        v.push(local.to_path_buf());
    }
    v
}

/// Change one top-level key in a settings file, keeping the rest of the file (comments too).
pub fn set_key(path: &Path, key: &str, value: &str) -> Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = text.parse().with_context(|| format!("parsing {}", path.display()))?;
    doc[key] = toml_edit::value(value);
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    std::fs::write(path, doc.to_string()).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Set several values (dotted keys like "autobaud.enabled" go into that table), keeping the rest of the file.
pub fn set_values(path: &Path, values: Vec<(&str, toml_edit::Item)>) -> Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = text.parse().with_context(|| format!("parsing {}", path.display()))?;
    for (key, v) in values {
        match key.split_once('.') {
            Some((table, k)) => {
                if doc.get(table).is_none() {
                    doc[table] = toml_edit::table();
                }
                doc[table][k] = v;
            }
            None => doc[key] = v,
        }
    }
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    std::fs::write(path, doc.to_string()).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

pub fn set_key_bool(path: &Path, key: &str, value: bool) -> Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut doc: toml_edit::DocumentMut = text.parse().with_context(|| format!("parsing {}", path.display()))?;
    doc[key] = toml_edit::value(value);
    std::fs::write(path, doc.to_string()).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Where a profile argument points: an existing path, or a name in the profiles folder.
pub fn profile_path(arg: &str) -> Option<PathBuf> {
    let p = Path::new(arg);
    if p.exists() || arg.contains('/') || arg.contains('\\') || arg.ends_with(".toml") {
        return Some(p.to_path_buf());
    }
    config_dir().map(|d| d.join("profiles").join(format!("{arg}.toml")))
}

pub fn load(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let cfg: Config = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    cfg.validate()?;
    Ok(cfg)
}

pub fn save(cfg: &Config, path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
    }
    let text = toml::to_string_pretty(cfg)?;
    let header = "# autocom profile. Every key is optional; see `autocom --print-config` for all of them.\n\n";
    std::fs::write(path, format!("{header}{text}")).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        if self.baud == 0 {
            bail!("baud must be > 0");
        }
        for m in &self.autobaud.markers {
            regex::bytes::Regex::new(&m.pattern).with_context(|| format!("marker pattern {:?}", m.pattern))?;
            if m.baud == 0 {
                bail!("marker {:?}: baud must be > 0", m.pattern);
            }
        }
        for r in &self.display.rules {
            regex::Regex::new(&r.pattern).with_context(|| format!("color rule pattern {:?}", r.pattern))?;
            crate::ansi::parse_color_spec(&r.color).with_context(|| format!("color rule color {:?}", r.color))?;
        }
        if !(0.0..=1.0).contains(&self.autobaud.threshold) {
            bail!("autobaud.threshold must be between 0 and 1");
        }
        if !matches!(self.data_bits, 5..=8) {
            bail!("data_bits must be 5..8");
        }
        if !matches!(self.stop_bits, 1 | 2) {
            bail!("stop_bits must be 1 or 2");
        }
        crate::keys::parse_prefix(&self.input.prefix)?;
        for t in [&self.theme.banner, &self.theme.notice, &self.theme.error, &self.theme.autobaud, &self.theme.timestamp, &self.theme.silence, &self.theme.accent] {
            crate::ansi::parse_color_spec(t).with_context(|| format!("theme color {t:?}"))?;
        }
        for k in &self.keys {
            crate::keys::parse_binding_key(&k.key).with_context(|| format!("shortcut key {:?}", k.key))?;
            let n = [&k.send, &k.command, &k.shell].iter().filter(|x| !x.is_empty()).count();
            if n != 1 {
                bail!("shortcut {:?}: give exactly one of send, command, shell", k.key);
            }
        }
        for t in &self.triggers {
            regex::Regex::new(&t.pattern).with_context(|| format!("trigger pattern {:?}", t.pattern))?;
            if t.pattern.is_empty() {
                bail!("trigger: pattern is empty");
            }
            let acts = [&t.send, &t.command, &t.shell].iter().filter(|x| !x.is_empty()).count();
            if acts > 1 {
                bail!("trigger {:?}: give at most one of send, command, shell", t.pattern);
            }
            if acts == 0 && t.note.is_empty() && !t.bell {
                bail!("trigger {:?}: nothing to do (give send, command, shell, note or bell)", t.pattern);
            }
        }
        for (name, p) in [("display.show_only", &self.display.show_only), ("display.hide", &self.display.hide)] {
            crate::search::filter_regex(p).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        }
        if !matches!(self.input.reset_line.as_str(), "dtr" | "rts" | "both") {
            bail!("input.reset_line must be dtr, rts or both");
        }
        Ok(())
    }
}

/// Common baud rates for the wide scan, most likely first.
pub const WIDE_SCAN: &[u32] = &[
    115200, 460800, 230400, 921600, 57600, 38400, 19200, 9600, 74880, 250000, 500000, 1000000, 1500000, 2000000, 3000000,
];

/// Parse "115200, 460800 230400" into a list.
pub fn parse_baud_list(s: &str) -> Result<Vec<u32>> {
    let mut v = Vec::new();
    for part in s.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()) {
        let b: u32 = part.parse().with_context(|| format!("not a baud rate: {part:?}"))?;
        if b == 0 {
            bail!("baud must be > 0");
        }
        v.push(b);
    }
    Ok(v)
}

pub fn baud_list_string(v: &[u32]) -> String {
    v.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(", ")
}
