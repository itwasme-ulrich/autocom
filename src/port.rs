//! Serial port I/O.
//!
//! Two threads per open port, so reading and writing never wait for each other:
//!   * reader: blocking read with a short timeout, stamps each chunk with `Instant::now()`
//!     right when it returns, and sends it to the app.
//!   * supervisor (writer): owns the port settings, writes TX data, changes baud,
//!     DTR/RTS/BREAK, and reopens the port after it disappears.
//!
//! TX has two queues: `hi` (this app's keyboard and commands) is always drained before
//! `lo` (other sources such as shared ports). Each TX item is written whole.

use crate::config::Config;
use crate::AppEvent;
use crossbeam_channel::{select_biased, Receiver, Sender};
use serialport::{DataBits, FlowControl, Parity, SerialPort, SerialPortType, StopBits};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum PortCmd {
    Tx(Vec<u8>),
    SetBaud(u32),
    /// Change the port spec and reopen
    Reopen(String),
    /// New spec, baud and line settings (profile loaded), then reopen
    Configure { spec: String, baud: u32, line: LineSettings },
    Dtr(bool),
    Rts(bool),
    Break(Duration),
    /// Turn DTR and/or RTS off for this long, then back to their state (resets many boards)
    Pulse { dtr: bool, rts: bool, ms: u64 },
    /// Read CTS, DSR, RI, CD; answered with PortEvent::Modem
    QueryModem,
    /// Replay only: pause / resume
    Pause(bool),
    /// Replay only: speed factor (1.0 = recorded timing)
    Speed(f64),
    Quit,
}

/// Modem input lines (None when the port cannot report it).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ModemLines {
    pub cts: Option<bool>,
    pub dsr: Option<bool>,
    pub ri: Option<bool>,
    pub cd: Option<bool>,
}

#[derive(Debug)]
pub enum PortEvent {
    Opened { name: String, baud: u32, gen: u64 },
    Closed { reason: String },
    /// Data received. `gen` is the baud generation in force when the read started.
    Rx { t: Instant, gen: u64, data: Vec<u8> },
    BaudApplied { baud: u32, gen: u64 },
    Error(String),
    Modem(ModemLines),
    /// Sniffing: what the program that has the port sent to the device
    Sniffed { t: Instant, data: Vec<u8> },
    /// The port is open in another program: who has it (may be empty when it cannot be found out)
    Busy { path: String, holders: Vec<crate::holders::Holder> },
    /// Replay position: bytes done, total bytes
    ReplayPos { done: u64, total: u64, paused: bool },
}

#[derive(Clone)]
pub struct PortHandle {
    pub hi: Sender<PortCmd>,
    /// Lower priority TX (shared PTY/TCP clients, macros), queued behind `hi`.
    #[allow(dead_code)]
    pub lo: Sender<Vec<u8>>,
}

impl PortHandle {
    pub fn send(&self, cmd: PortCmd) {
        let _ = self.hi.send(cmd);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineSettings {
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow: FlowControl,
}

impl LineSettings {
    pub fn from_config(c: &Config) -> LineSettings {
        LineSettings {
            data_bits: match c.data_bits {
                5 => DataBits::Five,
                6 => DataBits::Six,
                7 => DataBits::Seven,
                _ => DataBits::Eight,
            },
            parity: match c.parity.to_ascii_lowercase().as_str() {
                "even" | "e" => Parity::Even,
                "odd" | "o" => Parity::Odd,
                _ => Parity::None,
            },
            stop_bits: if c.stop_bits == 2 { StopBits::Two } else { StopBits::One },
            flow: match c.flow.to_ascii_lowercase().as_str() {
                "hardware" | "rtscts" | "hw" => FlowControl::Hardware,
                "software" | "xonxoff" | "sw" => FlowControl::Software,
                _ => FlowControl::None,
            },
        }
    }
    pub fn short(&self) -> String {
        let d = match self.data_bits {
            DataBits::Five => '5',
            DataBits::Six => '6',
            DataBits::Seven => '7',
            DataBits::Eight => '8',
        };
        let p = match self.parity {
            Parity::None => 'N',
            Parity::Even => 'E',
            Parity::Odd => 'O',
        };
        let s = if self.stop_bits == StopBits::Two { '2' } else { '1' };
        format!("{d}{p}{s}")
    }
}

/// Port description for `--list` and for resolving specs.
#[derive(Clone)]
pub struct PortInfo {
    pub name: String,
    pub vid_pid: Option<(u16, u16)>,
    pub serial: Option<String>,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
    pub by_id: Option<String>,
}

pub fn list_ports() -> Vec<PortInfo> {
    let by_id = by_id_links();
    let mut out = Vec::new();
    for p in serialport::available_ports().unwrap_or_default() {
        let mut info = PortInfo { name: p.port_name.clone(), vid_pid: None, serial: None, product: None, manufacturer: None, by_id: None };
        if let SerialPortType::UsbPort(u) = &p.port_type {
            info.vid_pid = Some((u.vid, u.pid));
            info.serial = u.serial_number.clone();
            info.product = u.product.clone();
            info.manufacturer = u.manufacturer.clone();
        }
        info.by_id = by_id.iter().find(|(_, target)| *target == p.port_name).map(|(l, _)| l.clone());
        out.push(info);
    }
    // Virtual ports (socat, test tools) usually live as /tmp/tty* links to /dev/pts/N: list them too.
    #[cfg(unix)]
    if let Ok(rd) = std::fs::read_dir("/tmp") {
        let mut v: Vec<String> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("tty")))
            .filter(|p| std::fs::canonicalize(p).is_ok_and(|t| t.starts_with("/dev/pts") || t.starts_with("/dev/tty")))
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        v.sort();
        for name in v {
            out.push(PortInfo { name, vid_pid: None, serial: None, product: Some("virtual".into()), manufacturer: None, by_id: None });
        }
    }
    // On Linux keep only ports that are likely real (USB, ACM, or ones with by-id links); ttyS* lists dozens.
    #[cfg(target_os = "linux")]
    {
        let real: Vec<PortInfo> = out
            .into_iter()
            .filter(|p| p.vid_pid.is_some() || p.by_id.is_some() || !p.name.starts_with("/dev/ttyS"))
            .collect();
        return real;
    }
    #[allow(unreachable_code)]
    out
}

/// (link path, resolved target) for /dev/serial/by-id on Linux.
fn by_id_links() -> Vec<(String, String)> {
    #[allow(unused_mut)]
    let mut v = Vec::new();
    #[cfg(unix)]
    if let Ok(rd) = std::fs::read_dir("/dev/serial/by-id") {
        for e in rd.flatten() {
            let link = e.path();
            if let Ok(t) = std::fs::canonicalize(&link) {
                v.push((link.to_string_lossy().into_owned(), t.to_string_lossy().into_owned()));
            }
        }
    }
    v
}

/// Turn a port spec into a path to open, or None if no such port is present now.
pub fn resolve(spec: &str) -> Option<String> {
    let s = spec.trim();
    let looks_like_path = s.starts_with('/') || s.starts_with('.') || s.starts_with("\\\\") || {
        let u = s.to_ascii_uppercase();
        u.starts_with("COM") && u[3..].chars().all(|c| c.is_ascii_digit()) && s.len() > 3
    };
    if looks_like_path {
        #[cfg(unix)]
        {
            return if std::path::Path::new(s).exists() { Some(s.to_string()) } else { None };
        }
        #[cfg(not(unix))]
        {
            return Some(s.to_string());
        }
    }
    let ports = list_ports();
    if s.is_empty() || s.eq_ignore_ascii_case("auto") {
        return ports.iter().find(|p| p.vid_pid.is_some()).or(ports.first()).map(|p| p.name.clone());
    }
    // VID:PID[:SERIAL]
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() >= 2 && parts[0].len() == 4 && parts[1].len() == 4 {
        if let (Ok(v), Ok(p)) = (u16::from_str_radix(parts[0], 16), u16::from_str_radix(parts[1], 16)) {
            let want_serial = parts.get(2).map(|x| x.to_string());
            return ports
                .iter()
                .find(|x| x.vid_pid == Some((v, p)) && want_serial.as_ref().is_none_or(|ws| x.serial.as_deref() == Some(ws.as_str())))
                .map(|x| x.name.clone());
        }
    }
    // Word: match by-id link name, product, serial, port name.
    let w = s.to_ascii_lowercase();
    ports
        .iter()
        .find(|p| {
            [p.by_id.as_deref(), p.product.as_deref(), p.serial.as_deref(), p.manufacturer.as_deref(), Some(p.name.as_str())]
                .iter()
                .flatten()
                .any(|f| f.to_ascii_lowercase().contains(&w))
        })
        .map(|p| p.name.clone())
}

pub struct Shared {
    pub gen: AtomicU64,
}

/// Start the supervisor thread. Returns the handle used to send commands.
pub fn spawn(spec: String, baud: u32, line: LineSettings, reconnect: bool, reconnect_ms: u64, reconnect_baud: u32, events: Sender<AppEvent>) -> PortHandle {
    let (hi_tx, hi_rx) = crossbeam_channel::unbounded::<PortCmd>();
    let (lo_tx, lo_rx) = crossbeam_channel::unbounded::<Vec<u8>>();
    thread::Builder::new()
        .name("port-supervisor".into())
        .spawn(move || {
            let mut sup = Supervisor {
                spec,
                baud,
                line,
                reconnect,
                reconnect_ms,
                reconnect_baud,
                events,
                port: None,
                reader_stop: Arc::new(AtomicBool::new(false)),
                reader_dead: Arc::new(AtomicBool::new(false)),
                shared: Arc::new(Shared { gen: AtomicU64::new(0) }),
                ever_opened: false,
                last_error: String::new(),
                dtr: true,
                rts: true,
            };
            sup.run(hi_rx, lo_rx);
        })
        .expect("spawn port thread");
    PortHandle { hi: hi_tx, lo: lo_tx }
}

struct Supervisor {
    spec: String,
    baud: u32,
    line: LineSettings,
    reconnect: bool,
    reconnect_ms: u64,
    reconnect_baud: u32,
    events: Sender<AppEvent>,
    port: Option<Box<dyn SerialPort>>,
    reader_stop: Arc<AtomicBool>,
    reader_dead: Arc<AtomicBool>,
    shared: Arc<Shared>,
    ever_opened: bool,
    last_error: String,
    dtr: bool,
    rts: bool,
}

impl Supervisor {
    fn emit(&self, e: PortEvent) {
        let _ = self.events.send(AppEvent::Port(e));
    }

    fn run(&mut self, hi: Receiver<PortCmd>, lo: Receiver<Vec<u8>>) {
        self.serve(hi, lo);
        // Let go of the device right away: the reader thread holds its own handle.
        self.reader_stop.store(true, Ordering::SeqCst);
        self.port = None;
    }

    fn serve(&mut self, hi: Receiver<PortCmd>, lo: Receiver<Vec<u8>>) {
        let mut next_try = Instant::now();
        let mut gave_up = false;
        loop {
            if self.port.is_some() && self.reader_dead.load(Ordering::SeqCst) {
                self.close("port lost (unplugged?)");
                if !self.reconnect {
                    gave_up = true;
                }
                next_try = Instant::now() + Duration::from_millis(self.reconnect_ms);
            }
            if self.port.is_none() && !gave_up && Instant::now() >= next_try {
                self.try_open();
                if self.port.is_none() {
                    if !self.ever_opened && !self.reconnect {
                        gave_up = true;
                    }
                    next_try = Instant::now() + Duration::from_millis(self.reconnect_ms.max(50));
                }
            }
            let wait = if self.port.is_some() { Duration::from_millis(100) } else { Duration::from_millis(self.reconnect_ms.clamp(20, 100)) };
            // The app's own commands always win over other TX sources.
            let cmd = match hi.try_recv() {
                Ok(c) => Some(c),
                Err(crossbeam_channel::TryRecvError::Disconnected) => break,
                Err(crossbeam_channel::TryRecvError::Empty) => {
                    select_biased! {
                        recv(hi) -> c => match c { Ok(c) => Some(c), Err(_) => break },
                        recv(lo) -> d => match d { Ok(d) => Some(PortCmd::Tx(d)), Err(_) => None },
                        default(wait) => None,
                    }
                }
            };
            let Some(cmd) = cmd else { continue };
            match cmd {
                PortCmd::Quit => break,
                PortCmd::Tx(data) => self.write(&data),
                PortCmd::SetBaud(b) => self.set_baud(b),
                PortCmd::Configure { spec, baud, line } => {
                    self.spec = spec;
                    self.baud = baud;
                    self.line = line;
                    if self.port.is_some() {
                        self.close("settings changed, reopening");
                    }
                    gave_up = false;
                    next_try = Instant::now();
                }
                PortCmd::Reopen(spec) => {
                    self.spec = spec;
                    if self.port.is_some() {
                        self.close("reopening");
                    }
                    gave_up = false;
                    next_try = Instant::now();
                }
                PortCmd::Dtr(on) => {
                    self.dtr = on;
                    if let Some(p) = self.port.as_mut() {
                        if let Err(e) = p.write_data_terminal_ready(on) {
                            self.emit(PortEvent::Error(format!("DTR: {e}")));
                        }
                    }
                }
                PortCmd::Rts(on) => {
                    self.rts = on;
                    if let Some(p) = self.port.as_mut() {
                        if let Err(e) = p.write_request_to_send(on) {
                            self.emit(PortEvent::Error(format!("RTS: {e}")));
                        }
                    }
                }
                PortCmd::Pulse { dtr, rts, ms } => {
                    if let Some(p) = self.port.as_mut() {
                        let r = (|| -> serialport::Result<()> {
                            if dtr {
                                p.write_data_terminal_ready(false)?;
                            }
                            if rts {
                                p.write_request_to_send(false)?;
                            }
                            thread::sleep(Duration::from_millis(ms));
                            if dtr {
                                p.write_data_terminal_ready(self.dtr)?;
                            }
                            if rts {
                                p.write_request_to_send(self.rts)?;
                            }
                            Ok(())
                        })();
                        if let Err(e) = r {
                            self.emit(PortEvent::Error(format!("reset pulse: {e}")));
                        }
                    }
                }
                PortCmd::QueryModem => {
                    if let Some(p) = self.port.as_mut() {
                        let m = ModemLines { cts: p.read_clear_to_send().ok(), dsr: p.read_data_set_ready().ok(), ri: p.read_ring_indicator().ok(), cd: p.read_carrier_detect().ok() };
                        self.emit(PortEvent::Modem(m));
                    }
                }
                PortCmd::Pause(_) | PortCmd::Speed(_) => {}
                PortCmd::Break(d) => {
                    if let Some(p) = self.port.as_mut() {
                        let r = p.set_break().and_then(|_| {
                            thread::sleep(d);
                            p.clear_break()
                        });
                        if let Err(e) = r {
                            self.emit(PortEvent::Error(format!("BREAK: {e}")));
                        }
                    }
                }
            }
        }
        if self.port.is_some() {
            self.reader_stop.store(true, Ordering::SeqCst);
            self.port = None;
        }
    }

    fn write(&mut self, data: &[u8]) {
        let Some(p) = self.port.as_mut() else { return };
        if let Err(e) = p.write_all(data).and_then(|_| p.flush()) {
            // A failed write usually means the device went away; the reader will notice too.
            self.emit(PortEvent::Error(format!("write: {e}")));
        }
    }

    fn set_baud(&mut self, b: u32) {
        self.baud = b;
        if let Some(p) = self.port.as_mut() {
            if let Err(e) = p.set_baud_rate(b) {
                self.emit(PortEvent::Error(format!("set baud {b}: {e}")));
                return;
            }
            // Bytes already queued were received at the old speed.
            let _ = p.clear(serialport::ClearBuffer::Input);
        }
        let gen = self.shared.gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.emit(PortEvent::BaudApplied { baud: b, gen });
    }

    fn close(&mut self, reason: &str) {
        self.reader_stop.store(true, Ordering::SeqCst);
        self.port = None;
        self.emit(PortEvent::Closed { reason: reason.to_string() });
    }

    fn try_open(&mut self) {
        let Some(path) = resolve(&self.spec) else {
            let msg = format!("{}: not present", self.spec);
            if msg != self.last_error {
                self.emit(PortEvent::Error(format!("{msg}, waiting for it")));
                self.last_error = msg;
            }
            return;
        };
        if self.ever_opened && self.reconnect_baud != 0 {
            self.baud = self.reconnect_baud;
        }
        let builder = serialport::new(&path, self.baud)
            .data_bits(self.line.data_bits)
            .parity(self.line.parity)
            .stop_bits(self.line.stop_bits)
            .flow_control(self.line.flow)
            .timeout(Duration::from_millis(10));
        let mut port = match builder.open() {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("{path}: {e}");
                if msg != self.last_error {
                    let hint = if cfg!(target_os = "linux") && e.to_string().to_lowercase().contains("permission") {
                        "  (add yourself to the dialout group: sudo usermod -aG dialout $USER, then log in again)"
                    } else {
                        ""
                    };
                    self.emit(PortEvent::Error(format!("{msg}{hint}")));
                    if crate::holders::is_busy_error(&e.to_string()) {
                        self.emit(PortEvent::Busy { path: path.clone(), holders: crate::holders::find(&path) });
                    }
                    self.last_error = msg;
                }
                return;
            }
        };
        let _ = port.write_data_terminal_ready(self.dtr);
        let _ = port.write_request_to_send(self.rts);
        let reader = match port.try_clone() {
            Ok(r) => r,
            Err(e) => {
                self.emit(PortEvent::Error(format!("{path}: clone for reader: {e}")));
                return;
            }
        };
        self.last_error.clear();
        self.reader_stop = Arc::new(AtomicBool::new(false));
        self.reader_dead = Arc::new(AtomicBool::new(false));
        let gen = self.shared.gen.fetch_add(1, Ordering::SeqCst) + 1;
        spawn_reader(reader, self.reader_stop.clone(), self.reader_dead.clone(), self.shared.clone(), self.events.clone());
        self.port = Some(port);
        self.ever_opened = true;
        self.emit(PortEvent::Opened { name: path, baud: self.baud, gen });
        self.emit(PortEvent::BaudApplied { baud: self.baud, gen });
    }
}

fn spawn_reader(mut port: Box<dyn SerialPort>, stop: Arc<AtomicBool>, dead: Arc<AtomicBool>, shared: Arc<Shared>, events: Sender<AppEvent>) {
    thread::Builder::new()
        .name("port-reader".into())
        .spawn(move || {
            let mut buf = vec![0u8; 8192];
            let mut zero_reads = 0u32;
            while !stop.load(Ordering::SeqCst) {
                let gen = shared.gen.load(Ordering::SeqCst);
                match port.read(&mut buf) {
                    Ok(0) => {
                        // Some drivers return 0 instead of an error after a hangup.
                        zero_reads += 1;
                        if zero_reads > 50 {
                            dead.store(true, Ordering::SeqCst);
                            break;
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                    Ok(n) => {
                        zero_reads = 0;
                        let t = Instant::now();
                        if events.send(AppEvent::Port(PortEvent::Rx { t, gen, data: buf[..n].to_vec() })).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut || e.kind() == std::io::ErrorKind::Interrupted || e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => {
                        dead.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
        })
        .expect("spawn reader thread");
}

/// Play back a raw log as if it came from a device. With the timing file written next to it
/// (`<file>.time`), chunks come with their recorded gaps; without it, at the speed of `baud`.
pub fn spawn_replay(path: std::path::PathBuf, baud: u32, speed: f64, events: Sender<AppEvent>) -> anyhow::Result<PortHandle> {
    use anyhow::Context;
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let mut tpath = path.clone().into_os_string();
    tpath.push(".time");
    // Each timing line: "<milliseconds since the epoch> <byte count>"
    let mut chunks: Vec<(u64, usize)> = Vec::new();
    if let Ok(t) = std::fs::read_to_string(&tpath) {
        let mut total = 0usize;
        for l in t.lines() {
            let mut it = l.split_whitespace();
            if let (Some(a), Some(b)) = (it.next().and_then(|x| x.parse().ok()), it.next().and_then(|x| x.parse().ok())) {
                if total + b > data.len() {
                    break;
                }
                total += b;
                chunks.push((a, b));
            }
        }
        if total < data.len() {
            chunks.push((chunks.last().map(|c| c.0).unwrap_or(0), data.len() - total));
        }
    }
    let timed = !chunks.is_empty();
    if !timed {
        // 10 bits per byte on the wire, 64-byte chunks.
        let ms_per_chunk = (64.0 * 10.0 * 1000.0 / baud.max(1) as f64).max(0.0);
        let mut off = 0usize;
        let mut t = 0f64;
        while off < data.len() {
            let n = 64.min(data.len() - off);
            chunks.push((t as u64, n));
            off += n;
            t += ms_per_chunk;
        }
    }
    let (hi_tx, hi_rx) = crossbeam_channel::unbounded::<PortCmd>();
    let (lo_tx, _lo_rx) = crossbeam_channel::unbounded::<Vec<u8>>();
    let name = format!("replay {}{}", path.display(), if timed { "" } else { " (no timing file)" });
    thread::Builder::new()
        .name("replay".into())
        .spawn(move || {
            let emit = |e: PortEvent| events.send(AppEvent::Port(e)).is_ok();
            emit(PortEvent::Opened { name, baud, gen: 1 });
            emit(PortEvent::BaudApplied { baud, gen: 1 });
            let total = data.len() as u64;
            let mut speed = speed.max(0.01);
            let mut paused = false;
            let mut off = 0usize;
            let mut prev_t: Option<u64> = None;
            let mut last_pos = Instant::now();
            let mut i = 0usize;
            while i < chunks.len() {
                let (t, n) = chunks[i];
                // Recorded gap, capped so long pauses between sessions do not stall the replay.
                let gap = prev_t.map(|p| t.saturating_sub(p).min(5000)).unwrap_or(0);
                let mut due = Instant::now() + Duration::from_secs_f64(gap as f64 / 1000.0 / speed);
                loop {
                    let now = Instant::now();
                    let wait = if paused { Duration::from_millis(200) } else { due.saturating_duration_since(now) };
                    if !paused && wait.is_zero() {
                        break;
                    }
                    match hi_rx.recv_timeout(wait) {
                        Ok(PortCmd::Quit) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                        Ok(PortCmd::Pause(p)) => {
                            paused = p;
                            emit(PortEvent::ReplayPos { done: off as u64, total, paused });
                            if !paused {
                                due = Instant::now();
                            }
                        }
                        Ok(PortCmd::Speed(s)) => speed = s.max(0.01),
                        Ok(PortCmd::SetBaud(b)) => {
                            emit(PortEvent::BaudApplied { baud: b, gen: 1 });
                        }
                        Ok(_) | Err(_) => {}
                    }
                }
                prev_t = Some(t);
                if !emit(PortEvent::Rx { t: Instant::now(), gen: 1, data: data[off..off + n].to_vec() }) {
                    return;
                }
                off += n;
                i += 1;
                if last_pos.elapsed() > Duration::from_millis(250) {
                    last_pos = Instant::now();
                    emit(PortEvent::ReplayPos { done: off as u64, total, paused });
                }
            }
            emit(PortEvent::ReplayPos { done: total, total, paused: false });
            emit(PortEvent::Closed { reason: "replay finished".into() });
            // Stay alive for commands until the app quits.
            while let Ok(c) = hi_rx.recv() {
                if matches!(c, PortCmd::Quit) {
                    break;
                }
            }
        })
        .expect("spawn replay thread");
    Ok(PortHandle { hi: hi_tx, lo: lo_tx })
}
