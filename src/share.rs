//! Sharing the open port with other programs.
//!
//! * TCP server (all systems): every client gets what the device sends, and what a client
//!   sends goes to the device (unless sharing is read-only).
//! * Virtual serial port (Linux, macOS): a pseudo terminal with a fixed link name such as
//!   `/tmp/ttyAUTOCOM`, so programs that only speak to serial ports can use the device too.
//!
//! autocom keeps showing everything. Data from clients is queued behind the keyboard, so
//! typing in autocom always goes first.

use crate::AppEvent;
use crossbeam_channel::{bounded, Sender, TrySendError};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug)]
pub enum ShareEvent {
    Connected { who: String },
    Disconnected { who: String },
    /// Bytes a client wants to send to the device
    Data { who: String, data: Vec<u8> },
    Error(String),
}

/// Chunks queued per client before it counts as too slow and data is dropped for it.
const CLIENT_QUEUE: usize = 512;

struct Client {
    tx: Sender<Vec<u8>>,
    /// To close a TCP client when sharing stops.
    stream: Option<TcpStream>,
}

#[derive(Default)]
struct Hub {
    clients: Mutex<HashMap<u64, Client>>,
    next: AtomicU64,
}

impl Hub {
    fn add(&self, c: Client) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        self.clients.lock().unwrap().insert(id, c);
        id
    }
    fn remove(&self, id: u64) {
        if let Some(c) = self.clients.lock().unwrap().remove(&id) {
            if let Some(s) = c.stream {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
        }
    }
}

struct Server {
    stop: Arc<AtomicBool>,
    ids: Arc<Mutex<Vec<u64>>>,
    /// What to show: "127.0.0.1:7777" or "/tmp/ttyAUTOCOM -> /dev/pts/4"
    label: String,
    #[cfg(unix)]
    link: Option<std::path::PathBuf>,
}

impl Server {
    fn shutdown(self, hub: &Hub) {
        self.stop.store(true, Ordering::SeqCst);
        for id in self.ids.lock().unwrap().drain(..) {
            hub.remove(id);
        }
        #[cfg(unix)]
        if let Some(l) = &self.link {
            if std::fs::symlink_metadata(l).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
                let _ = std::fs::remove_file(l);
            }
        }
    }
}

pub struct Share {
    hub: Arc<Hub>,
    tcp: Option<Server>,
    pty: Option<Server>,
    events: Sender<AppEvent>,
}

/// "7777" -> 127.0.0.1:7777, ":7777" -> all interfaces, "host:port" as given.
pub fn parse_addr(s: &str) -> Result<SocketAddr, String> {
    let s = s.trim();
    let full = if s.chars().all(|c| c.is_ascii_digit()) {
        format!("127.0.0.1:{s}")
    } else if let Some(p) = s.strip_prefix(':') {
        format!("0.0.0.0:{p}")
    } else {
        s.to_string()
    };
    full.to_socket_addrs().map_err(|e| format!("bad address {s:?}: {e}"))?.next().ok_or_else(|| format!("bad address {s:?}"))
}

impl Share {
    pub fn new(events: Sender<AppEvent>) -> Share {
        Share { hub: Arc::new(Hub::default()), tcp: None, pty: None, events }
    }

    /// Device data to every client. Never blocks: a client that does not keep up loses data.
    pub fn broadcast(&self, data: &[u8]) {
        let clients = self.hub.clients.lock().unwrap();
        for c in clients.values() {
            match c.tx.try_send(data.to_vec()) {
                Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
            }
        }
    }

    /// Connected TCP clients.
    pub fn clients(&self) -> usize {
        self.hub.clients.lock().unwrap().values().filter(|c| c.stream.is_some()).count()
    }

    pub fn tcp_label(&self) -> Option<&str> {
        self.tcp.as_ref().map(|s| s.label.as_str())
    }

    pub fn pty_label(&self) -> Option<&str> {
        self.pty.as_ref().map(|s| s.label.as_str())
    }

    pub fn active(&self) -> bool {
        self.tcp.is_some() || self.pty.is_some()
    }

    pub fn stop_tcp(&mut self) {
        if let Some(s) = self.tcp.take() {
            s.shutdown(&self.hub);
        }
    }

    pub fn stop_pty(&mut self) {
        if let Some(s) = self.pty.take() {
            s.shutdown(&self.hub);
        }
    }

    pub fn stop_all(&mut self) {
        self.stop_tcp();
        self.stop_pty();
    }

    /// Start (or restart) the TCP server. Returns the address it listens on.
    pub fn start_tcp(&mut self, addr: &str) -> Result<String, String> {
        self.stop_tcp();
        let a = parse_addr(addr)?;
        let listener = TcpListener::bind(a).map_err(|e| format!("cannot listen on {a}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let label = listener.local_addr().map(|a| a.to_string()).unwrap_or_else(|_| a.to_string());
        let stop = Arc::new(AtomicBool::new(false));
        let ids = Arc::new(Mutex::new(Vec::new()));
        let (hub, ev, st, idl) = (self.hub.clone(), self.events.clone(), stop.clone(), ids.clone());
        thread::Builder::new()
            .name("share-tcp".into())
            .spawn(move || {
                while !st.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((s, peer)) => {
                            let _ = s.set_nonblocking(false);
                            let _ = s.set_nodelay(true);
                            tcp_client(s, peer, &hub, &ev, &idl);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(100)),
                        Err(e) => {
                            let _ = ev.send(AppEvent::Share(ShareEvent::Error(format!("TCP server: {e}"))));
                            thread::sleep(Duration::from_millis(500));
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        self.tcp = Some(Server {
            stop,
            ids,
            label: label.clone(),
            #[cfg(unix)]
            link: None,
        });
        Ok(label)
    }

    /// Create the virtual serial port with a link at `path`. Returns "path -> /dev/pts/N".
    #[cfg(unix)]
    pub fn start_pty(&mut self, path: &str) -> Result<String, String> {
        self.stop_pty();
        let (server, label) = pty::start(path, &self.hub, &self.events)?;
        self.pty = Some(server);
        Ok(label)
    }

    #[cfg(not(unix))]
    pub fn start_pty(&mut self, _path: &str) -> Result<String, String> {
        Err("a virtual serial port needs Linux or macOS; on Windows use the TCP server".into())
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn tcp_client(s: TcpStream, peer: SocketAddr, hub: &Arc<Hub>, ev: &Sender<AppEvent>, ids: &Arc<Mutex<Vec<u64>>>) {
    let (Ok(mut rd), Ok(mut wr), Ok(kill)) = (s.try_clone(), s.try_clone(), s.try_clone()) else { return };
    let who = format!("TCP client {peer}");
    let (tx, rx) = bounded::<Vec<u8>>(CLIENT_QUEUE);
    let id = hub.add(Client { tx, stream: Some(kill) });
    ids.lock().unwrap().push(id);
    let _ = ev.send(AppEvent::Share(ShareEvent::Connected { who: who.clone() }));
    let _ = thread::Builder::new().name("share-tcp-w".into()).spawn(move || {
        for d in rx {
            if wr.write_all(&d).is_err() {
                break;
            }
        }
    });
    let (hub, ev, ids) = (hub.clone(), ev.clone(), ids.clone());
    let _ = thread::Builder::new().name("share-tcp-r".into()).spawn(move || {
        let mut buf = vec![0u8; 4096];
        loop {
            match rd.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if ev.send(AppEvent::Share(ShareEvent::Data { who: who.clone(), data: buf[..n].to_vec() })).is_err() {
                        break;
                    }
                }
            }
        }
        let known = {
            let mut l = ids.lock().unwrap();
            let had = l.contains(&id);
            l.retain(|x| *x != id);
            had
        };
        hub.remove(id);
        if known {
            let _ = ev.send(AppEvent::Share(ShareEvent::Disconnected { who }));
        }
    });
}

#[cfg(unix)]
mod pty {
    use super::*;
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::path::PathBuf;

    pub(super) fn start(path: &str, hub: &Arc<Hub>, ev: &Sender<AppEvent>) -> Result<(Server, String), String> {
        let link = crate::log::expand_tilde(path.trim());
        if link.as_os_str().is_empty() {
            return Err("give a path for the virtual port, e.g. /tmp/ttyAUTOCOM".into());
        }
        match std::fs::symlink_metadata(&link) {
            Ok(m) if m.file_type().is_symlink() => std::fs::remove_file(&link).map_err(|e| format!("cannot replace {}: {e}", link.display()))?,
            Ok(_) => return Err(format!("{} exists and is not a link; choose another path", link.display())),
            Err(_) => {}
        }
        let (mut m, mut s): (libc::c_int, libc::c_int) = (-1, -1);
        // SAFETY: openpty fills two fds; name/termios/winsize may be null.
        let r = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
        if r != 0 {
            return Err(format!("cannot create a pseudo terminal: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: both fds were just returned by openpty and are owned here.
        let master = unsafe { File::from_raw_fd(m) };
        let slave = unsafe { File::from_raw_fd(s) };
        // Raw, no echo: otherwise the device's output would be echoed back and sent to the device.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(s, &mut t) == 0 {
                libc::cfmakeraw(&mut t);
                libc::tcsetattr(s, libc::TCSANOW, &t);
            }
            libc::fcntl(m, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(s, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let dev = std::fs::read_link(format!("/proc/self/fd/{s}")).ok().or_else(|| {
            // SAFETY: ttyname returns a static buffer or null.
            let p = unsafe { libc::ttyname(s) };
            (!p.is_null()).then(|| PathBuf::from(unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned()))
        });
        let dev = dev.ok_or("cannot find the pseudo terminal's name")?;
        std::os::unix::fs::symlink(&dev, &link).map_err(|e| format!("cannot create {}: {e}", link.display()))?;
        let label = format!("{} -> {}", link.display(), dev.display());

        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = bounded::<Vec<u8>>(CLIENT_QUEUE);
        let id = hub.add(Client { tx, stream: None });
        let ids = Arc::new(Mutex::new(vec![id]));
        let mut wr = master.try_clone().map_err(|e| e.to_string())?;
        let mut rd = master;
        let who = format!("virtual port {}", link.display());

        // Writer: device data into the pseudo terminal. While no program reads it, the buffer fills;
        // then old data is thrown away so the next program to open the port starts with fresh output.
        let (st, sl) = (stop.clone(), slave);
        let _ = thread::Builder::new().name("share-pty-w".into()).spawn(move || {
            let mfd = wr.as_raw_fd();
            for d in rx {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                let mut p = libc::pollfd { fd: mfd, events: libc::POLLOUT, revents: 0 };
                // SAFETY: one valid pollfd.
                let ready = unsafe { libc::poll(&mut p, 1, 20) };
                if ready <= 0 {
                    unsafe { libc::tcflush(sl.as_raw_fd(), libc::TCIFLUSH) };
                }
                if wr.write_all(&d).is_err() {
                    break;
                }
            }
            drop(sl);
        });

        // Reader: what a program writes to the virtual port goes to the device.
        let (st, ev2) = (stop.clone(), ev.clone());
        let _ = thread::Builder::new().name("share-pty-r".into()).spawn(move || {
            let mut buf = vec![0u8; 4096];
            let fd = rd.as_raw_fd();
            while !st.load(Ordering::SeqCst) {
                let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
                // SAFETY: one valid pollfd.
                let r = unsafe { libc::poll(&mut p, 1, 200) };
                if r <= 0 || p.revents & libc::POLLIN == 0 {
                    if p.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                        thread::sleep(Duration::from_millis(100));
                    }
                    continue;
                }
                match rd.read(&mut buf) {
                    Ok(0) => thread::sleep(Duration::from_millis(50)),
                    Ok(n) => {
                        if ev2.send(AppEvent::Share(ShareEvent::Data { who: who.clone(), data: buf[..n].to_vec() })).is_err() {
                            break;
                        }
                    }
                    Err(_) => thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        Ok((Server { stop, ids, label: label.clone(), link: Some(link) }, label))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addr() {
        assert_eq!(parse_addr("7777").unwrap().to_string(), "127.0.0.1:7777");
        assert_eq!(parse_addr(":7777").unwrap().to_string(), "0.0.0.0:7777");
        assert!(parse_addr("nonsense").is_err());
    }

    #[test]
    fn tcp_roundtrip() {
        let (etx, erx) = crossbeam_channel::unbounded();
        let mut sh = Share::new(etx);
        let addr = sh.start_tcp("127.0.0.1:0").unwrap();
        let mut c = TcpStream::connect(&addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        match erx.recv_timeout(Duration::from_secs(2)).unwrap() {
            AppEvent::Share(ShareEvent::Connected { .. }) => {}
            e => panic!("{e:?}"),
        }
        sh.broadcast(b"hello");
        let mut b = [0u8; 5];
        c.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"hello");
        c.write_all(b"ls\r").unwrap();
        match erx.recv_timeout(Duration::from_secs(2)).unwrap() {
            AppEvent::Share(ShareEvent::Data { data, .. }) => assert_eq!(data, b"ls\r"),
            e => panic!("{e:?}"),
        }
        assert_eq!(sh.clients(), 1);
        sh.stop_all();
        assert_eq!(sh.clients(), 0);
    }
}
