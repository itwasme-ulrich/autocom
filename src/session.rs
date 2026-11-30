//! Background sessions: autocom keeps running (port open, data received, logged, triggers
//! firing) after its window or tab is closed, and `autocom -A` shows it again exactly as it was.
//!
//! A small background process owns a pseudo terminal with the real autocom inside. It keeps
//! its own copy of that screen, with scrollback, so a window that attaches later first gets the
//! full picture and then the live output. Windows connect over 127.0.0.1 and prove themselves
//! with a random token that only the session file (readable by this user) holds.

use crate::termio::{self, ModeTracker};
use anyhow::{bail, Context, Result};
use crossbeam_channel::{bounded, unbounded, Sender, TrySendError};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Written by autocom inside a session to ask for the window to be detached.
pub const DETACH_OSC: &[u8] = b"\x1b]7766;detach\x07";
/// Set for the program inside a session: its name.
pub const ENV: &str = "AUTOCOM_SESSION";

// Frame kinds. Window -> session:
const HELLO: u8 = 1;
const INPUT: u8 = 2;
const RESIZE: u8 = 3;
const KILL: u8 = 4;
// Session -> window:
const OUTPUT: u8 = 10;
const EXIT: u8 = 11;
const DETACHED: u8 = 12;
const BAD_AUTH: u8 = 13;

/// One running session, as its file describes it.
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub name: String,
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub started: String,
    pub title: String,
    pub command: String,
}

pub fn dir() -> Result<PathBuf> {
    let d = crate::config::state_dir().context("no folder for session files (HOME or LOCALAPPDATA not set)")?.join("sessions");
    std::fs::create_dir_all(&d).with_context(|| format!("create {}", d.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    }
    Ok(d)
}

fn info_path(name: &str) -> Result<PathBuf> {
    Ok(dir()?.join(format!("{name}.session")))
}

/// A session name from a port spec: "/dev/ttyUSB0" -> "ttyUSB0", "COM5" -> "COM5".
pub fn name_for(spec: Option<&str>) -> String {
    let s = spec.unwrap_or("autocom");
    let base = s.rsplit(['/', '\\']).next().unwrap_or(s);
    sanitize(base)
}

pub fn sanitize(s: &str) -> String {
    let v: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).collect();
    let v = v.trim_matches(['-', '.']).to_string();
    if v.is_empty() {
        "autocom".into()
    } else {
        v.chars().take(40).collect()
    }
}

fn write_info(info: &Info) -> Result<()> {
    let p = info_path(&info.name)?;
    let tmp = p.with_extension("tmp");
    let text = format!(
        "name={}\npid={}\nport={}\ntoken={}\nstarted={}\ntitle={}\ncommand={}\n",
        info.name,
        info.pid,
        info.port,
        info.token,
        info.started,
        info.title.replace('\n', " "),
        info.command.replace('\n', " ")
    );
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp).with_context(|| format!("write {}", tmp.display()))?;
        f.write_all(text.as_bytes())?;
    }
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

fn read_info(p: &std::path::Path) -> Option<Info> {
    let text = std::fs::read_to_string(p).ok()?;
    let mut i = Info::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k {
            "name" => i.name = v.into(),
            "pid" => i.pid = v.parse().ok()?,
            "port" => i.port = v.parse().ok()?,
            "token" => i.token = v.into(),
            "started" => i.started = v.into(),
            "title" => i.title = v.into(),
            "command" => i.command = v.into(),
            _ => {}
        }
    }
    (!i.name.is_empty() && i.port != 0).then_some(i)
}

fn alive(i: &Info) -> bool {
    TcpStream::connect_timeout(&([127, 0, 0, 1], i.port).into(), Duration::from_millis(300)).is_ok()
}

/// Running sessions, oldest first. Files of sessions that are gone are removed.
pub fn list() -> Vec<Info> {
    let Ok(d) = dir() else { return vec![] };
    let mut v = Vec::new();
    for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("session") {
            continue;
        }
        match read_info(&p) {
            Some(i) if alive(&i) => v.push(i),
            _ => {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    v.sort_by(|a, b| a.started.cmp(&b.started));
    v
}

pub fn find(name: &str) -> Option<Info> {
    list().into_iter().find(|i| i.name == name)
}

fn write_frame(w: &mut impl Write, kind: u8, data: &[u8]) -> io::Result<()> {
    let mut b = Vec::with_capacity(data.len() + 5);
    b.push(kind);
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(data);
    w.write_all(&b)?;
    w.flush()
}

fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(data.len() + 5);
    b.push(kind);
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(data);
    b
}

fn read_frame(r: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut h = [0u8; 5];
    r.read_exact(&mut h)?;
    let n = u32::from_le_bytes([h[1], h[2], h[3], h[4]]) as usize;
    if n > 64 << 20 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut d = vec![0u8; n];
    r.read_exact(&mut d)?;
    Ok((h[0], d))
}

fn random_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut s = String::new();
    for i in 0..2u64 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s
}

// ---------- starting a session ----------

/// Start a session in the background running `autocom <args>`, and wait until it accepts windows.
pub fn spawn(name: &str, args: &[OsString]) -> Result<Info> {
    let exe = std::env::current_exe().context("own program path")?;
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--session-daemon").arg(name).arg(format!("{rows}x{cols}")).arg("--").args(args);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own session: closing the terminal (SIGHUP) does not reach it.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().context("start the background session")?;
    let p = info_path(name)?;
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        if let Some(i) = read_info(&p) {
            if alive(&i) {
                return Ok(i);
            }
        }
        if let Ok(Some(st)) = child.try_wait() {
            let log = dir().map(|d| d.join(format!("{name}.log"))).ok();
            let why = log.and_then(|l| std::fs::read_to_string(l).ok()).unwrap_or_default();
            bail!("the background session ended at once ({st}) {}", why.trim());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    bail!("the background session did not start in time")
}

// ---------- the background process ----------

struct Callbacks {
    title: Option<String>,
}

impl vt100::Callbacks for Callbacks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = Some(String::from_utf8_lossy(title).into_owned());
    }
    fn set_window_icon_name(&mut self, _: &mut vt100::Screen, _: &[u8]) {}
}

enum Msg {
    Out(Vec<u8>),
    Client(TcpStream, u16, u16),
    Input(u64, Vec<u8>),
    Resize(u64, u16, u16),
    Gone(u64),
    Kill,
    Exit(String),
}

struct Client {
    id: u64,
    tx: Sender<Vec<u8>>,
    stream: TcpStream,
}

fn nz(v: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(v.max(2)).unwrap_or(std::num::NonZeroU16::MIN)
}

fn log_line(name: &str, text: &str) {
    if let Ok(d) = dir() {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join(format!("{name}.log"))) {
            let _ = writeln!(f, "{} {text}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        }
    }
}

/// Entry point of the background process: `autocom --session-daemon NAME ROWSxCOLS -- args...`
pub fn daemon_main(argv: &[OsString]) -> Result<()> {
    let name = argv.first().and_then(|s| s.to_str()).context("session name")?.to_string();
    let size = argv.get(1).and_then(|s| s.to_str()).unwrap_or("24x80");
    let (rows, cols) = size.split_once('x').and_then(|(r, c)| Some((r.parse::<u16>().ok()?, c.parse::<u16>().ok()?))).unwrap_or((24, 80));
    let args: Vec<OsString> = argv.iter().skip(2).skip_while(|a| a.to_str() != Some("--")).skip(1).cloned().collect();
    let r = daemon(&name, rows, cols, &args);
    if let Err(e) = &r {
        log_line(&name, &format!("error: {e:#}"));
    }
    if let Ok(p) = info_path(&name) {
        let _ = std::fs::remove_file(p);
    }
    r
}

fn daemon(name: &str, rows: u16, cols: u16, args: &[OsString]) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").context("listen on 127.0.0.1")?;
    let port = listener.local_addr()?.port();
    let token = random_token();
    let command = std::iter::once("autocom".to_string()).chain(args.iter().map(|a| a.to_string_lossy().into_owned())).collect::<Vec<_>>().join(" ");
    let mut info = Info { name: name.to_string(), pid: std::process::id(), port, token: token.clone(), started: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(), title: String::new(), command };

    let pty = portable_pty::native_pty_system();
    let pair = pty.openpty(portable_pty::PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }).map_err(|e| anyhow::anyhow!("{e}"))?;
    let exe = std::env::current_exe()?;
    let mut cb = portable_pty::CommandBuilder::new(exe);
    cb.args(args);
    cb.env(ENV, name);
    if std::env::var_os("TERM").is_none() {
        cb.env("TERM", "xterm-256color");
    }
    if let Ok(d) = std::env::current_dir() {
        cb.cwd(d);
    }
    let mut child = pair.slave.spawn_command(cb).map_err(|e| anyhow::anyhow!("{e}"))?;
    drop(pair.slave);
    let mut killer = child.clone_killer();
    let mut reader = pair.master.try_clone_reader().map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut writer = pair.master.take_writer().map_err(|e| anyhow::anyhow!("{e}"))?;
    let master = pair.master;
    write_info(&info)?;

    let (tx, rx) = unbounded::<Msg>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 65536];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(Msg::Out(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let st = child.wait();
            let _ = tx.send(Msg::Exit(match st {
                Ok(s) if s.success() => "autocom ended".into(),
                Ok(s) => format!("autocom ended ({s:?})"),
                Err(e) => format!("autocom ended: {e}"),
            }));
        });
    }
    {
        let tx = tx.clone();
        let token = token.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let tx = tx.clone();
                let token = token.clone();
                std::thread::spawn(move || handshake(s, &token, &tx));
            }
        });
    }

    let mut parser = vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 5000, Callbacks { title: None });
    let mut size = (rows, cols);
    let mut client: Option<Client> = None;
    let mut next_id = 0u64;
    let mut tail: Vec<u8> = Vec::new();
    let drop_client = |c: &mut Option<Client>, kind: u8, why: &str| {
        if let Some(c) = c.take() {
            let _ = c.tx.try_send(frame(kind, why.as_bytes()));
            // Let the writer send the last frame, then close.
            let s = c.stream;
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                let _ = s.shutdown(Shutdown::Both);
            });
        }
    };
    loop {
        let Ok(m) = rx.recv() else { break };
        match m {
            Msg::Out(data) => {
                parser.process(&data);
                // Look for the detach request, also when it is split across reads.
                let mut scan = std::mem::take(&mut tail);
                scan.extend_from_slice(&data);
                let mut out = data;
                if let Some(pos) = find_sub(&scan, DETACH_OSC) {
                    let _ = pos;
                    out = remove_all(&out, DETACH_OSC);
                    drop_client(&mut client, DETACHED, "detached");
                }
                tail = scan[scan.len().saturating_sub(DETACH_OSC.len() - 1)..].to_vec();
                if let Some(c) = &client {
                    match c.tx.try_send(frame(OUTPUT, &out)) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => drop_client(&mut client, DETACHED, "the window did not keep up"),
                        Err(TrySendError::Disconnected(_)) => client = None,
                    }
                }
                if let Some(t) = parser.callbacks_mut().title.take() {
                    if t != info.title {
                        info.title = t;
                        let _ = write_info(&info);
                    }
                }
            }
            Msg::Client(stream, r, c) => {
                drop_client(&mut client, DETACHED, "attached in another window");
                next_id += 1;
                let id = next_id;
                let (ctx, crx) = bounded::<Vec<u8>>(4096);
                let Ok(mut ws) = stream.try_clone() else { continue };
                std::thread::spawn(move || {
                    for f in crx {
                        if ws.write_all(&f).and_then(|_| ws.flush()).is_err() {
                            break;
                        }
                    }
                });
                if let Ok(mut rs) = stream.try_clone() {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        loop {
                            match read_frame(&mut rs) {
                                Ok((INPUT, d)) => {
                                    let _ = tx.send(Msg::Input(id, d));
                                }
                                Ok((RESIZE, d)) => {
                                    if let Some((r, c)) = parse_size(&d) {
                                        let _ = tx.send(Msg::Resize(id, r, c));
                                    }
                                }
                                Ok((KILL, _)) => {
                                    let _ = tx.send(Msg::Kill);
                                }
                                Ok(_) => {}
                                Err(_) => break,
                            }
                        }
                        let _ = tx.send(Msg::Gone(id));
                    });
                }
                // The window gets the whole screen first, then the live output.
                let snap = snapshot(parser.screen(), &info.title);
                let _ = ctx.try_send(frame(OUTPUT, &snap));
                client = Some(Client { id, tx: ctx, stream });
                if (r, c) != size && r > 1 && c > 1 {
                    size = (r, c);
                    parser.screen_mut().set_size(nz(r), nz(c));
                    let _ = master.resize(portable_pty::PtySize { rows: r, cols: c, pixel_width: 0, pixel_height: 0 });
                }
            }
            Msg::Input(id, d) => {
                if client.as_ref().is_some_and(|c| c.id == id) {
                    let _ = writer.write_all(&d);
                    let _ = writer.flush();
                }
            }
            Msg::Resize(id, r, c) => {
                if client.as_ref().is_some_and(|c| c.id == id) && (r, c) != size && r > 1 && c > 1 {
                    size = (r, c);
                    parser.screen_mut().set_size(nz(r), nz(c));
                    let _ = master.resize(portable_pty::PtySize { rows: r, cols: c, pixel_width: 0, pixel_height: 0 });
                }
            }
            Msg::Gone(id) => {
                if client.as_ref().is_some_and(|c| c.id == id) {
                    client = None;
                }
            }
            Msg::Kill => {
                let _ = killer.kill();
            }
            Msg::Exit(why) => {
                if let Ok(p) = info_path(name) {
                    let _ = std::fs::remove_file(p);
                }
                // Give the last output a moment to arrive.
                let until = Instant::now() + Duration::from_millis(300);
                while let Ok(Msg::Out(d)) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    if let Some(c) = &client {
                        let _ = c.tx.try_send(frame(OUTPUT, &remove_all(&d, DETACH_OSC)));
                    }
                }
                log_line(name, &why);
                drop_client(&mut client, EXIT, &why);
                std::thread::sleep(Duration::from_millis(400));
                break;
            }
        }
    }
    Ok(())
}

fn handshake(mut s: TcpStream, token: &str, tx: &Sender<Msg>) {
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let Ok((HELLO, d)) = read_frame(&mut s) else { return };
    let text = String::from_utf8_lossy(&d).into_owned();
    let mut it = text.split_whitespace();
    if it.next() != Some(token) {
        let _ = write_frame(&mut s, BAD_AUTH, b"wrong token");
        return;
    }
    let r = it.next().and_then(|x| x.parse().ok()).unwrap_or(24);
    let c = it.next().and_then(|x| x.parse().ok()).unwrap_or(80);
    let _ = s.set_read_timeout(None);
    let _ = tx.send(Msg::Client(s, r, c));
}

fn parse_size(d: &[u8]) -> Option<(u16, u16)> {
    let t = std::str::from_utf8(d).ok()?;
    let (r, c) = t.trim().split_once(' ')?;
    Some((r.parse().ok()?, c.parse().ok()?))
}

fn find_sub(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn remove_all(h: &[u8], n: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(h.len());
    let mut i = 0;
    while i < h.len() {
        if h[i..].starts_with(n) {
            i += n.len();
        } else {
            out.push(h[i]);
            i += 1;
        }
    }
    out
}

/// Bytes that draw `s` on a fresh terminal: the scrollback and screen (normal screen),
/// or the full-screen view as it is, then the cursor and input modes.
pub fn snapshot(s: &vt100::Screen, title: &str) -> Vec<u8> {
    let mut o = String::from("\x1b[0m\x1b[H\x1b[2J");
    if !title.is_empty() {
        o.push_str(&format!("\x1b]0;{title}\x07"));
    }
    if s.alternate_screen() {
        o.push_str("\x1b[?1049h\x1b[H\x1b[2J");
        o.push_str(&s.state_formatted());
    } else {
        let mut body = String::new();
        let mut st = vt100::capture::BasicFormattedCaptureState::default();
        let _ = s.write_contents_formatted_basic(&mut body, vt100::capture::BasicFormattedCaptureRange::Full(&mut st));
        // Leave out the empty rows below the text and the cursor, so the picture does not
        // depend on the new window having the same height.
        let (cr, cc) = s.cursor_position();
        let (rows, cols) = s.size();
        let last_text = s.rows(0, cols.get()).collect::<Vec<_>>().iter().rposition(|r| !r.trim().is_empty()).unwrap_or(0) as u16;
        let keep = last_text.max(cr);
        let mut drop = rows.get().saturating_sub(1).saturating_sub(keep);
        while drop > 0 {
            match body.rfind('\n') {
                Some(i) => body.truncate(i),
                None => break,
            }
            drop -= 1;
        }
        o.push_str(&body.replace('\n', "\r\n"));
        o.push_str("\x1b[0m");
        if keep > cr {
            o.push_str(&format!("\x1b[{}A", keep - cr));
        }
        o.push_str(&format!("\x1b[{}G", cc + 1));
        o.push_str(&s.attributes_formatted());
        o.push_str(&s.input_mode_formatted());
        o.push_str(if s.hide_cursor() { "\x1b[?25l" } else { "\x1b[?25h" });
    }
    o.into_bytes()
}

// ---------- the window side ----------

/// How an attached window ended.
pub enum Ended {
    Detached(String),
    Exited(String),
}

/// Show a session in this terminal until it is detached or ends.
pub fn attach(info: &Info) -> Result<Ended> {
    let mut s = TcpStream::connect(("127.0.0.1", info.port)).with_context(|| format!("connect to session {}", info.name))?;
    let _ = s.set_nodelay(true);
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    write_frame(&mut s, HELLO, format!("{} {rows} {cols}", info.token).as_bytes())?;
    crossterm::terminal::enable_raw_mode().context("terminal raw mode")?;
    {
        let mut o = io::stdout().lock();
        // Keep the terminal's own title to put back afterwards.
        let _ = o.write_all(b"\x1b[22;0t");
        let _ = o.flush();
    }
    let modes = Arc::new(Mutex::new(ModeTracker::default()));
    let (done_tx, done_rx) = bounded::<Ended>(4);
    // Session output -> this terminal.
    {
        let mut rs = s.try_clone()?;
        let done_tx = done_tx.clone();
        let modes = modes.clone();
        std::thread::spawn(move || {
            let mut out = io::stdout();
            let mut mouse = 0u16;
            let ended = loop {
                match read_frame(&mut rs) {
                    Ok((OUTPUT, d)) => {
                        let _ = out.write_all(&d);
                        let _ = out.flush();
                        if let Ok(mut m) = modes.lock() {
                            m.feed(&d);
                            // Windows consoles report the mouse only when asked through the console API.
                            if cfg!(windows) && m.modes.mouse != mouse {
                                mouse = m.modes.mouse;
                                if mouse > 0 {
                                    let _ = crossterm::execute!(out, crossterm::event::EnableMouseCapture);
                                } else {
                                    let _ = crossterm::execute!(out, crossterm::event::DisableMouseCapture);
                                }
                            }
                        }
                    }
                    Ok((EXIT, d)) => break Ended::Exited(String::from_utf8_lossy(&d).into_owned()),
                    Ok((DETACHED, d)) => break Ended::Detached(String::from_utf8_lossy(&d).into_owned()),
                    Ok((BAD_AUTH, _)) => break Ended::Exited("the session refused this window (token)".into()),
                    Ok(_) => {}
                    Err(_) => break Ended::Exited("connection to the session closed".into()),
                }
            };
            let _ = done_tx.send(ended);
        });
    }
    // Keys -> session.
    {
        let mut ws = s.try_clone()?;
        #[cfg(unix)]
        std::thread::spawn(move || {
            // The terminal's own bytes go through unchanged (keys, mouse, paste).
            let mut buf = [0u8; 4096];
            let mut stdin = io::stdin().lock();
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if write_frame(&mut ws, INPUT, &buf[..n]).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        #[cfg(not(unix))]
        {
            let modes = modes.clone();
            std::thread::spawn(move || {
                while let Ok(ev) = crossterm::event::read() {
                    let m = modes.lock().map(|m| m.modes).unwrap_or_default();
                    let b = termio::event_bytes(&ev, &m);
                    if !b.is_empty() && write_frame(&mut ws, INPUT, &b).is_err() {
                        break;
                    }
                }
            });
        }
    }
    // Size changes -> session.
    {
        let mut ws = s.try_clone()?;
        std::thread::spawn(move || {
            let mut last = (cols, rows);
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let now = crossterm::terminal::size().unwrap_or(last);
                if now != last {
                    last = now;
                    if write_frame(&mut ws, RESIZE, format!("{} {}", now.1, now.0).as_bytes()).is_err() {
                        break;
                    }
                }
            }
        });
    }
    let ended = done_rx.recv().unwrap_or(Ended::Exited("connection to the session closed".into()));
    let _ = s.shutdown(Shutdown::Both);
    let _ = crossterm::execute!(io::stdout(), crossterm::event::DisableMouseCapture);
    {
        let mut o = io::stdout().lock();
        let _ = o.write_all(termio::RESET_MODES.as_bytes());
        let _ = o.write_all(b"\x1b[23;0t\r\n");
        let _ = o.flush();
    }
    let _ = crossterm::terminal::disable_raw_mode();
    Ok(ended)
}

/// Ask a session to end (the program inside is stopped).
pub fn kill(info: &Info) -> Result<()> {
    let mut s = TcpStream::connect(("127.0.0.1", info.port))?;
    write_frame(&mut s, HELLO, format!("{} 0 0", info.token).as_bytes())?;
    write_frame(&mut s, KILL, b"")?;
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_ports() {
        assert_eq!(name_for(Some("/dev/ttyUSB0")), "ttyUSB0");
        assert_eq!(name_for(Some("COM5")), "COM5");
        assert_eq!(name_for(Some("0403:6001")), "0403-6001");
        assert_eq!(name_for(None), "autocom");
        assert_eq!(remove_all(b"ab\x1b]7766;detach\x07cd", DETACH_OSC), b"abcd".to_vec());
    }

    #[test]
    fn snapshot_redraws_the_screen() {
        let mut p = vt100::Parser::new(nz(5), nz(20), 100);
        p.process(b"line1\r\nline2\r\n\x1b[31mred\x1b[0m");
        let snap = snapshot(p.screen(), "t");
        let mut q = vt100::Parser::new(nz(5), nz(20), 100);
        q.process(&snap);
        assert_eq!(q.screen().contents(), p.screen().contents());
        assert_eq!(q.screen().cursor_position(), p.screen().cursor_position());
        // A shorter window shows the same last lines and the cursor after "red".
        let mut q = vt100::Parser::new(nz(2), nz(20), 100);
        q.process(&snap);
        assert_eq!(q.screen().contents(), "line2\nred");
        assert_eq!(q.screen().cursor_position(), (1, 3));
        // Scrolled-off lines come along.
        let mut p = vt100::Parser::new(nz(3), nz(20), 100);
        p.process(b"a\r\nb\r\nc\r\nd\r\ne");
        let mut q = vt100::Parser::new(nz(10), nz(20), 100);
        q.process(&snapshot(p.screen(), ""));
        assert_eq!(q.screen().contents(), "a\nb\nc\nd\ne");
    }
}
