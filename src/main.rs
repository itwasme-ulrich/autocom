//! autocom: serial debug terminal for embedded work.

mod ansi;
mod app;
mod autobaud;
mod clipboard;
mod config;
mod history;
mod holders;
mod keys;
mod log;
mod panes;
mod port;
mod render;
mod search;
mod session;
mod share;
mod sniff;
mod termio;
mod transfer;
mod trigger;
mod theme;
mod ui;

use anyhow::{Context, Result};
use clap::Parser;
use config::{ColorMode, Config, EnterMode, HexMode, Marker, ScreenMode, TsMode};
use std::io::IsTerminal;
use std::path::PathBuf;

#[derive(Debug)]
pub enum AppEvent {
    Port(port::PortEvent),
    Term(crossterm::event::Event),
    InputClosed,
    /// Output of a shortcut's shell command (line, is_error)
    Shell(String, bool),
    /// TCP clients and the virtual port
    Share(share::ShareEvent),
    /// File transfer progress
    Transfer(transfer::TransferEvent),
    /// A trigger's delayed action is due
    TriggerDue(usize),
}

#[derive(Parser, Debug)]
#[command(name = "autocom", version, about = "Serial debug terminal: autobaud, timestamps, hex, colors, logging, raw and TUI modes.", after_help = AFTER_HELP)]
struct Cli {
    /// Port: /dev/ttyUSB0, COM5, /dev/serial/by-id/..., VID:PID (0403:6001), a word from the port name, or "auto"
    port: Option<String>,
    /// More ports: each gets its own pane
    #[arg(value_name = "MORE_PORTS")]
    more_ports: Vec<String>,
    /// Panes: several autocom windows side by side (one per port given; Alt+\ adds more)
    #[arg(long)]
    panes: bool,
    /// Baud rate to start with
    #[arg(short, long)]
    baud: Option<u32>,
    /// Profile name (in the config folder) or path to a TOML file
    #[arg(short, long)]
    profile: Option<String>,
    /// Bauds this board uses, tried first by autobaud: "115200,460800,230400"
    #[arg(long, value_name = "LIST")]
    scan: Option<String>,
    /// Turn autobaud off
    #[arg(long)]
    no_auto: bool,
    /// Do not scan the wide baud list, only --scan
    #[arg(long)]
    no_wide: bool,
    /// Baud marker "REGEX=BAUD" or "REGEX => BAUD": switch baud when the text matches (repeatable)
    #[arg(short, long, value_name = "REGEX=BAUD")]
    marker: Vec<String>,
    /// Timestamp: off, time, datetime, relative, delta
    #[arg(short, long, value_name = "MODE")]
    timestamp: Option<String>,
    /// strftime format for time/datetime timestamps, e.g. "%H:%M:%S%.6f"
    #[arg(long, value_name = "FMT")]
    ts_format: Option<String>,
    /// Hex view: off, dump, escaped
    #[arg(long, value_name = "MODE")]
    hex: Option<String>,
    /// Colors: all, rules, device, off
    #[arg(long, value_name = "MODE")]
    color: Option<String>,
    /// Start in the TUI with a separate input line
    #[arg(long)]
    tui: bool,
    /// Log what is shown to a file (default name from the profile: autocom_YYYYmmdd_HHMMSS.log)
    #[arg(short, long, value_name = "FILE", num_args = 0..=1, default_missing_value = "")]
    log: Option<String>,
    /// Also log the raw received bytes to <log>.raw
    #[arg(long)]
    log_raw: bool,
    /// What Enter sends: cr, lf, crlf
    #[arg(long, value_name = "MODE")]
    enter: Option<String>,
    /// Show what you type locally
    #[arg(long)]
    echo: bool,
    /// Silence line after this many seconds without data (0 = off)
    #[arg(long, value_name = "SECS")]
    silence: Option<f64>,
    /// Command prefix key, e.g. ctrl-a (default ctrl-t)
    #[arg(long, value_name = "KEY")]
    prefix: Option<String>,
    /// Exit when the port goes away instead of waiting for it
    #[arg(long)]
    no_reconnect: bool,
    /// Data bits, parity, stop bits, e.g. 8N1, 7E1
    #[arg(long, value_name = "8N1")]
    frame: Option<String>,
    /// Flow control: none, hardware, software
    #[arg(long, value_name = "MODE")]
    flow: Option<String>,
    /// Play back a raw log (FILE.raw, written with --log-raw) instead of opening a port
    #[arg(long, value_name = "FILE")]
    replay: Option<PathBuf>,
    /// Replay speed: 2 = twice as fast, 0 = as fast as possible
    #[arg(long, value_name = "X", default_value_t = 1.0)]
    speed: f64,
    /// Share the port over TCP: 7777 (this computer), :7777 (all networks) or ADDR:PORT
    #[arg(long, value_name = "ADDR")]
    tcp: Option<String>,
    /// Share the port as a virtual serial port (Linux, macOS), e.g. /tmp/ttyAUTOCOM
    #[arg(long, value_name = "PATH", num_args = 0..=1, default_missing_value = "/tmp/ttyAUTOCOM")]
    pty: Option<String>,
    /// Other programs only receive; what they send is dropped
    #[arg(long)]
    share_read_only: bool,
    /// Connect to the configured port without showing the port list
    #[arg(short = 'y', long)]
    no_ask: bool,
    /// Run in a background session: closing the window keeps autocom running (-S=NAME to name it;
    /// the default name comes from the port). If that session runs already, show it.
    #[arg(short = 'S', long, value_name = "NAME", num_args = 0..=1, require_equals = true, default_missing_value = "")]
    session: Option<String>,
    /// Show a background session again (the only one, or by name)
    #[arg(short = 'A', long, value_name = "NAME", num_args = 0..=1, default_missing_value = "")]
    attach: Option<String>,
    /// List background sessions and exit
    #[arg(long)]
    sessions: bool,
    /// Show which programs have PORT open, and exit
    #[arg(long, value_name = "PORT")]
    who: Option<String>,
    /// Watch the port's traffic while another program has it open (Linux, USB adapters; read only)
    #[arg(long)]
    sniff: bool,
    /// End a background session
    #[arg(long, value_name = "NAME")]
    kill: Option<String>,
    /// (internal) settings of a window that became a pane
    #[arg(long, hide = true)]
    pane_config: Option<PathBuf>,
    /// (internal) earlier lines of a window that became a pane
    #[arg(long, hide = true)]
    history_from: Option<PathBuf>,
    /// List serial ports and exit
    #[arg(short = 'L', long)]
    list: bool,
    /// Print the effective configuration as TOML and exit
    #[arg(long)]
    print_config: bool,
    /// Save the effective configuration as a profile (name or path) and exit
    #[arg(long, value_name = "NAME")]
    save_profile: Option<String>,
}

const AFTER_HELP: &str = "\
Keys (prefix Ctrl-T, then): q quit, m menu, ? help, a autobaud, +/- baud, t timestamp,
  s silence, h hex, c colors, l log, i raw/TUI, e echo, d/r DTR/RTS, b BREAK,
  T timing, D detach. Ctrl-T ? lists everything.
Examples:
  autocom /dev/ttyUSB0 -b 460800 --scan 115200,460800,230400 -m 'RESTARTING=115200'
  autocom 0403:6001 --tui -l
  autocom COM5 -p myboard
  autocom -S /dev/ttyUSB0       keep running after the window closes; autocom -A to come back
  autocom /dev/ttyUSB0 /dev/ttyUSB1   two ports side by side (panes)
  autocom --who /dev/ttyUSB0    which program has the port open
  sudo autocom --sniff /dev/ttyUSB0   watch a port another program has (Linux, USB adapters)";

fn parse_enum<T: Copy>(name: &str, v: &str, all: &[T], f: fn(T) -> &'static str) -> Result<T> {
    all.iter().copied().find(|x| f(*x) == v.to_ascii_lowercase()).with_context(|| format!("--{name}: unknown value {v:?} (one of: {})", all.iter().map(|x| f(*x)).collect::<Vec<_>>().join(", ")))
}

fn build_config(cli: &Cli) -> Result<(Config, Option<PathBuf>)> {
    let (mut cfg, path) = match &cli.profile {
        Some(p) => {
            let path = config::profile_path(p).context("no config folder")?;
            (config::load(&path)?, Some(path))
        }
        None => match config::default_path() {
            Some(p) if p.exists() => {
                let c = config::load(&p)?;
                (c, Some(p))
            }
            Some(p) => {
                // First run: write the defaults so there is a file to edit and reuse.
                let c = Config::default();
                let _ = config::save(&c, &p);
                (c, Some(p))
            }
            None => (Config::default(), None),
        },
    };
    // A window that became a pane: its settings as they were (the profile stays the one to save to).
    if let Some(f) = &cli.pane_config {
        cfg = config::load(f)?;
        let _ = std::fs::remove_file(f);
    }
    if let Some(p) = &cli.port {
        cfg.port = p.clone();
    }
    if let Some(b) = cli.baud {
        cfg.baud = b;
    }
    if let Some(s) = &cli.scan {
        cfg.autobaud.scan = config::parse_baud_list(s)?;
    }
    if cli.no_auto {
        cfg.autobaud.enabled = false;
    }
    if cli.no_wide {
        cfg.autobaud.wide_scan = false;
    }
    for m in &cli.marker {
        let (pat, baud) = m.rsplit_once("=>").or_else(|| m.rsplit_once('=')).with_context(|| format!("--marker {m:?}: expected REGEX=BAUD or REGEX=>BAUD"))?;
        let pat = if m.contains("=>") { pat.trim() } else { pat };
        let baud: u32 = baud.trim().parse().with_context(|| format!("--marker {m:?}: bad baud"))?;
        cfg.autobaud.markers.push(Marker { pattern: pat.to_string(), baud });
    }
    if let Some(t) = &cli.timestamp {
        cfg.display.timestamp = parse_enum("timestamp", t, &TsMode::ALL, TsMode::name)?;
    }
    if let Some(f) = &cli.ts_format {
        cfg.display.timestamp_format = f.clone();
    }
    if let Some(h) = &cli.hex {
        cfg.display.hex = parse_enum("hex", h, &HexMode::ALL, HexMode::name)?;
    }
    if let Some(c) = &cli.color {
        cfg.display.color = parse_enum("color", c, &ColorMode::ALL, ColorMode::name)?;
    }
    if cli.tui {
        cfg.display.mode = ScreenMode::Tui;
    }
    if cli.log_raw {
        cfg.log.raw = true;
    }
    if let Some(e) = &cli.enter {
        cfg.input.enter = parse_enum("enter", e, &EnterMode::ALL, EnterMode::name)?;
    }
    if cli.echo {
        cfg.input.local_echo = true;
    }
    if let Some(s) = cli.silence {
        if s <= 0.0 {
            cfg.display.silence = false;
        } else {
            cfg.display.silence = true;
            cfg.display.silence_threshold = s;
        }
    }
    if let Some(p) = &cli.prefix {
        cfg.input.prefix = p.clone();
    }
    if cli.no_reconnect {
        cfg.reconnect.enabled = false;
    }
    if let Some(f) = &cli.frame {
        let b = f.as_bytes();
        anyhow::ensure!(b.len() == 3, "--frame: expected like 8N1");
        cfg.data_bits = (b[0] as char).to_digit(10).context("--frame: data bits")? as u8;
        cfg.parity = match b[1].to_ascii_uppercase() {
            b'N' => "none",
            b'E' => "even",
            b'O' => "odd",
            _ => anyhow::bail!("--frame: parity must be N, E or O"),
        }
        .into();
        cfg.stop_bits = (b[2] as char).to_digit(10).context("--frame: stop bits")? as u8;
    }
    if let Some(f) = &cli.flow {
        cfg.flow = f.clone();
    }
    if let Some(t) = &cli.tcp {
        cfg.share.tcp = t.clone();
    }
    if let Some(p) = &cli.pty {
        cfg.share.pty = p.clone();
    }
    if cli.share_read_only {
        cfg.share.allow_write = false;
    }
    cfg.validate()?;
    Ok((cfg, path))
}

fn list() {
    let ports = port::list_ports();
    if ports.is_empty() {
        println!("no serial ports found");
        return;
    }
    for p in ports {
        let mut s = p.name.clone();
        if let Some((v, pid)) = p.vid_pid {
            s.push_str(&format!("  {v:04x}:{pid:04x}"));
        }
        for x in [&p.manufacturer, &p.product].into_iter().flatten() {
            s.push_str(&format!("  {x}"));
        }
        if let Some(sn) = &p.serial {
            s.push_str(&format!("  serial {sn}"));
        }
        println!("{s}");
        if let Some(b) = &p.by_id {
            println!("    {b}");
        }
    }
}

/// Full-screen port chooser before the session starts. None = the user quit.
fn pick_port(term: &mut app::Tui, cfg: &mut Config, profile: Option<&std::path::Path>) -> Result<Option<(String, bool)>> {
    use crossterm::event::{self, Event, KeyEventKind};
    use ui::picker::{PickResult, Picker};
    crossterm::execute!(std::io::stdout(), crossterm::terminal::EnterAlternateScreen)?;
    let _ = term.clear();
    let mut p = Picker::new(&cfg.port, ui::picker::Conn::from_config(cfg, cfg.baud), true);
    let result = loop {
        if STOP.load(std::sync::atomic::Ordering::Relaxed) {
            break None;
        }
        term.draw(|f| p.draw(f))?;
        if event::poll(std::time::Duration::from_millis(250))? {
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => match p.key(&k) {
                    PickResult::None => {}
                    PickResult::Cancel => break None,
                    PickResult::Chosen(s) => break Some((s, false)),
                    PickResult::Sniff(s) => break Some((s, true)),
                },
                Event::Resize(..) => {
                    let _ = term.autoresize();
                }
                _ => {}
            }
        } else {
            p.tick();
        }
    };
    crossterm::execute!(std::io::stdout(), crossterm::terminal::LeaveAlternateScreen)?;
    if result.is_some() && p.conn_changed {
        p.conn.apply(cfg);
        if let Some(path) = profile {
            let _ = p.conn.save(path);
        }
    }
    Ok(result)
}

struct TermGuard {
    raw: bool,
}

impl Drop for TermGuard {
    fn drop(&mut self) {
        if self.raw {
            let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture, crossterm::event::DisableBracketedPaste, crossterm::cursor::Show);
            let _ = crossterm::terminal::disable_raw_mode();
            println!();
        }
    }
}

/// The command line without the session flags: what the program inside a session runs with.
fn args_without_session(argv: &[std::ffi::OsString]) -> Vec<std::ffi::OsString> {
    argv.iter()
        .skip(1)
        .filter(|a| {
            let s = a.to_string_lossy();
            !(s == "-S" || s == "--session" || s.starts_with("-S=") || s.starts_with("--session="))
        })
        .cloned()
        .collect()
}

fn print_sessions() {
    let v = session::list();
    if v.is_empty() {
        println!("no background sessions (start one with: autocom -S [port])");
        return;
    }
    for i in v {
        println!("{:<16} {:<28} since {}  pid {}", i.name, if i.title.is_empty() { "-" } else { &i.title }, i.started, i.pid);
    }
}

/// Pick a session for -A: by name, the only one, or ask.
fn choose_session(name: &str) -> Result<session::Info> {
    let v = session::list();
    if !name.is_empty() {
        return v.into_iter().find(|i| i.name == name).with_context(|| format!("no background session named {name:?} (autocom --sessions lists them)"));
    }
    match v.len() {
        0 => anyhow::bail!("no background sessions (start one with: autocom -S [port])"),
        1 => Ok(v.into_iter().next().expect("one")),
        _ => {
            for (n, i) in v.iter().enumerate() {
                println!("{:>3}  {:<16} {:<28} since {}", n + 1, i.name, if i.title.is_empty() { "-" } else { &i.title }, i.started);
            }
            print!("Which one (number or name)? ");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let t = line.trim();
            let pick = t.parse::<usize>().ok().and_then(|n| v.get(n.wrapping_sub(1)).cloned()).or_else(|| v.iter().find(|i| i.name == t).cloned());
            pick.context("no such session")
        }
    }
}

fn cap_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn show_session(info: &session::Info) -> Result<()> {
    let name = info.name.clone();
    match session::attach(info)? {
        session::Ended::Detached(why) => {
            println!("[autocom] {}: session {name} keeps running in the background.", cap_first(why.trim()));
            println!("[autocom] Back to it: autocom -A {name}    List: autocom --sessions    End it: autocom --kill {name}");
        }
        session::Ended::Exited(why) => println!("[autocom] Session {name}: {}", why.trim()),
    }
    Ok(())
}

/// Set by SIGHUP/SIGTERM (window closed, `kill`): autocom ends cleanly (logs are flushed).
pub static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_stop_signal(_: libc::c_int) {
    STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn main() -> Result<()> {
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if argv.get(1).and_then(|a| a.to_str()) == Some("--session-daemon") {
        return session::daemon_main(&argv[2..]);
    }
    let cli = Cli::parse();
    if cli.list {
        list();
        return Ok(());
    }
    if cli.sessions {
        print_sessions();
        return Ok(());
    }
    if let Some(p) = &cli.who {
        return print_holders(p);
    }
    if let Some(name) = &cli.kill {
        let i = session::find(name).with_context(|| format!("no background session named {name:?}"))?;
        session::kill(&i)?;
        println!("ended session {name}");
        return Ok(());
    }
    if let Some(name) = &cli.attach {
        let i = choose_session(name)?;
        return show_session(&i);
    }
    let (cfg, profile_path) = build_config(&cli)?;
    if cli.print_config {
        print!("{}", toml::to_string_pretty(&cfg)?);
        return Ok(());
    }
    if let Some(name) = &cli.save_profile {
        let p = config::profile_path(name).context("no config folder")?;
        config::save(&cfg, &p)?;
        println!("saved {}", p.display());
        return Ok(());
    }

    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let in_session = std::env::var_os(session::ENV).is_some();
    if interactive && !in_session && (cli.session.is_some() || cfg.session.background) {
        let name = match cli.session.as_deref() {
            Some(n) if !n.is_empty() => session::sanitize(n),
            _ => session::name_for(cli.port.as_deref()),
        };
        let info = match session::find(&name) {
            Some(i) => i,
            None => session::spawn(&name, &args_without_session(&argv))?,
        };
        return show_session(&info);
    }
    if interactive && std::env::var_os("AUTOCOM_PANE").is_none() && (cli.panes || !cli.more_ports.is_empty()) {
        let ports: Vec<String> = cli.port.iter().chain(cli.more_ports.iter()).cloned().collect();
        let mut common = args_without_session(&argv);
        common.retain(|a| a.to_str() != Some("--panes"));
        for p in &ports {
            if let Some(i) = common.iter().rposition(|a| a.to_str() == Some(p.as_str())) {
                common.remove(i);
            }
        }
        let mut pane_args: Vec<Vec<std::ffi::OsString>> = ports.iter().map(|p| common.iter().cloned().chain(std::iter::once(p.into())).collect()).collect();
        if pane_args.is_empty() {
            pane_args.push(common.clone());
        }
        // Panes added later ask for their port.
        let base: Vec<std::ffi::OsString> = common.into_iter().filter(|a| !matches!(a.to_str(), Some("-y" | "--no-ask"))).collect();
        return panes::run(pane_args, base, panes::Start::Grid);
    }
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGHUP, on_stop_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_stop_signal as *const () as libc::sighandler_t);
    }
    let mut cfg = cfg;
    if !std::io::stdout().is_terminal() && cli.color.is_none() {
        cfg.display.color = ColorMode::Off;
    }
    #[cfg(windows)]
    {
        let _ = crossterm::ansi_support::supports_ansi();
    }

    let (tx, rx) = crossbeam_channel::unbounded::<AppEvent>();

    let log_explicit = cli.log.as_ref().filter(|s| !s.is_empty()).map(PathBuf::from);
    if cli.log.is_some() {
        cfg.log.enabled = true;
    }

    let _guard = TermGuard { raw: interactive };
    let mut tui = None;
    let mut sniff = cli.sniff;
    if interactive {
        crossterm::terminal::enable_raw_mode().context("terminal raw mode")?;
        tui = Some(ratatui::Terminal::new(ui::backend::QuietBackend::new()).context("terminal")?);
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste);
        // Restore the terminal on panic.
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture, crossterm::terminal::LeaveAlternateScreen, crossterm::cursor::Show);
            let _ = crossterm::terminal::disable_raw_mode();
            hook(info);
        }));
        // No port on the command line: let the user pick one (the last used one is preselected).
        if cli.port.is_none() && cfg.ask_port && !cli.no_ask && cli.replay.is_none() {
            match pick_port(tui.as_mut().expect("tui"), &mut cfg, profile_path.as_deref())? {
                Some((spec, sn)) => {
                    if let Some(p) = &profile_path {
                        let _ = config::set_key(p, "port", &spec);
                    }
                    cfg.port = spec;
                    sniff |= sn;
                }
                None => return Ok(()),
            }
        }
        let tx2 = tx.clone();
        std::thread::Builder::new()
            .name("keyboard".into())
            .spawn(move || loop {
                // Polling (not a blocking read) so the thread can stop when this window turns into panes.
                if KEYBOARD_STOP.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                match crossterm::event::poll(std::time::Duration::from_millis(50)) {
                    Ok(false) => continue,
                    Ok(true) => {}
                    Err(_) => {
                        let _ = tx2.send(AppEvent::InputClosed);
                        break;
                    }
                }
                match crossterm::event::read() {
                    Ok(ev) => {
                        if tx2.send(AppEvent::Term(ev)).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx2.send(AppEvent::InputClosed);
                        break;
                    }
                }
            })
            .context("keyboard thread")?;
    }
    let speed = if cli.speed <= 0.0 { f64::INFINITY } else { cli.speed };
    let handle = match &cli.replay {
        Some(f) => port::spawn_replay(f.clone(), cfg.baud, speed, tx.clone())?,
        None if sniff => sniff::spawn(cfg.port.clone(), tx.clone()),
        None => {
            let line = port::LineSettings::from_config(&cfg);
            port::spawn(cfg.port.clone(), cfg.baud, line, cfg.reconnect.enabled, cfg.reconnect.interval_ms, cfg.reconnect.baud, tx.clone())
        }
    };
    let tx2_app = tx.clone();
    drop(tx);

    if cli.replay.is_some() {
        cfg.share = Default::default();
    }
    let mut app = app::App::new(cfg, profile_path, handle, log_explicit, tui, tx2_app);
    if sniff {
        app.set_sniffing();
    }
    if cli.replay.is_some() {
        app.set_replay(speed);
    }
    if let Some(h) = &cli.history_from {
        if let Ok(text) = std::fs::read_to_string(h) {
            app.preload(text.lines());
        }
        let _ = std::fs::remove_file(h);
    }
    app.run(rx);
    if let Some(h) = app.take_pane_request() {
        KEYBOARD_STOP.store(true, std::sync::atomic::Ordering::SeqCst);
        drop(app);
        drop(_guard);
        // Let the port close before the pane opens it again.
        std::thread::sleep(std::time::Duration::from_millis(400));
        return become_panes(&cli, &argv, h);
    }
    Ok(())
}

/// Ctrl-T | in a normal window: the same port, settings and screen go on in a pane, and a new pane
/// next to it asks for another port.
fn print_holders(port: &str) -> Result<()> {
    let h = holders::find(port);
    if h.is_empty() {
        println!("No other program has {port} open.");
        if cfg!(windows) {
            println!("(On Windows only autocom background sessions can be found.)");
        } else if holders::maybe_hidden() {
            println!("(Other users' programs are only visible with sudo.)");
        }
    } else {
        for x in &h {
            println!("{}", x.describe());
        }
        println!("{}", if cfg!(windows) { "End one with: taskkill /PID PID" } else { "End one with: kill PID (or kill -9 PID)" });
    }
    Ok(())
}

static KEYBOARD_STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn become_panes(cli: &Cli, argv: &[std::ffi::OsString], h: app::PaneRequest) -> Result<()> {
    let tag = format!("{}-{}", std::process::id(), chrono::Local::now().format("%H%M%S%3f"));
    let cfg_file = std::env::temp_dir().join(format!("autocom-pane-{tag}.toml"));
    let hist_file = std::env::temp_dir().join(format!("autocom-pane-{tag}.txt"));
    config::save(&h.cfg, &cfg_file)?;
    std::fs::write(&hist_file, h.lines.join("\n"))?;
    let mut first: Vec<std::ffi::OsString> = Vec::new();
    if let Some(p) = &cli.profile {
        first.push("-p".into());
        first.push(p.into());
    }
    for a in ["--pane-config".into(), cfg_file.into_os_string(), "--history-from".into(), hist_file.into_os_string(), "-y".into()] {
        first.push(a);
    }
    let ports: Vec<String> = cli.port.iter().chain(cli.more_ports.iter()).cloned().collect();
    let mut base = args_without_session(argv);
    base.retain(|a| !matches!(a.to_str(), Some("--panes" | "-y" | "--no-ask")));
    for p in &ports {
        if let Some(i) = base.iter().rposition(|a| a.to_str() == Some(p.as_str())) {
            base.remove(i);
        }
    }
    let start = if h.down { panes::Start::SplitDown } else { panes::Start::SplitRight };
    panes::run(vec![first, base.clone()], base, start)
}
