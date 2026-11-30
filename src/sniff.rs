//! Sniffing: watch a USB serial adapter that another program has open, without opening it.
//!
//! Linux reports every USB transfer through usbmon (/dev/usbmonN, needs root or read access and the usbmon
//! module). The adapter's bulk endpoints carry the serial data, so both directions can be shown: what the device
//! sends and what the other program sends to it. Baud does not matter (the bytes are already decoded) and the
//! baud the other program set is shown when it is seen.

use crate::port::{PortCmd, PortEvent, PortHandle};
use crate::AppEvent;
use crossbeam_channel::Sender;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A USB serial adapter as found in sysfs.
#[derive(Debug, Clone, PartialEq)]
pub struct UsbTty {
    pub tty: String,
    pub bus: u16,
    pub dev: u8,
    pub driver: String,
    /// Bulk IN endpoint (with 0x80) and its packet size
    pub ep_in: u8,
    pub mps_in: usize,
    /// Bulk OUT endpoint
    pub ep_out: u8,
    /// The device has more than one interface (FTDI 2232/4232: affects baud decoding)
    pub multi: bool,
}

/// Find the adapter behind a tty, looking in `sys` (normally /sys).
pub fn usb_tty(sys: &Path, tty_path: &str) -> Result<UsbTty, String> {
    let real = std::fs::canonicalize(tty_path).map_err(|e| format!("{tty_path}: {e}"))?;
    let tty = real.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let class = sys.join("class/tty").join(&tty).join("device");
    let dev = std::fs::canonicalize(&class).map_err(|_| format!("{tty_path}: not a USB serial adapter (sniffing works with USB adapters only; for other ports let autocom open the port and share it with --pty)"))?;
    // Walk up to the USB interface (it has bInterfaceNumber).
    let mut iface = dev.clone();
    while !iface.join("bInterfaceNumber").exists() {
        if !iface.pop() || iface.as_os_str().len() <= sys.as_os_str().len() {
            return Err(format!("{tty_path}: not a USB serial adapter (sniffing works with USB adapters only; for other ports let autocom open the port and share it with --pty)"));
        }
    }
    let usbdev = iface.parent().ok_or("no USB device")?.to_path_buf();
    let read = |p: PathBuf| std::fs::read_to_string(&p).map(|s| s.trim().to_string()).map_err(|e| format!("{}: {e}", p.display()));
    let bus: u16 = read(usbdev.join("busnum"))?.parse().map_err(|_| "bad busnum")?;
    let devnum: u8 = read(usbdev.join("devnum"))?.parse().map_err(|_| "bad devnum")?;
    let driver = std::fs::read_link(iface.join("driver")).ok().and_then(|d| d.file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_default();
    let ifaces: Vec<PathBuf> = std::fs::read_dir(&usbdev)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.join("bInterfaceNumber").exists()).collect())
        .unwrap_or_default();
    let multi = ifaces.len() > 1;
    let mut eps = bulk_endpoints(&iface);
    if eps.iter().all(|e| e.0 & 0x80 == 0) || eps.iter().all(|e| e.0 & 0x80 != 0) {
        // CDC ACM: the data endpoints are on the data interface next to the control one.
        for i in &ifaces {
            if i != &iface && read(i.join("bInterfaceClass")).map(|c| c == "0a").unwrap_or(false) {
                eps = bulk_endpoints(i);
                break;
            }
        }
    }
    let ep_in = eps.iter().find(|e| e.0 & 0x80 != 0).copied();
    let ep_out = eps.iter().find(|e| e.0 & 0x80 == 0).copied();
    match (ep_in, ep_out) {
        (Some(i), Some(o)) => Ok(UsbTty { tty, bus, dev: devnum, driver, ep_in: i.0, mps_in: i.1.max(8), ep_out: o.0, multi }),
        _ => Err(format!("{tty}: no data endpoints found")),
    }
}

fn bulk_endpoints(iface: &Path) -> Vec<(u8, usize)> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(iface).into_iter().flatten().flatten() {
        let p = e.path();
        if !e.file_name().to_string_lossy().starts_with("ep_") {
            continue;
        }
        let r = |f: &str| std::fs::read_to_string(p.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        if u8::from_str_radix(&r("bmAttributes"), 16).map(|a| a & 3 == 2).unwrap_or(false) {
            if let Ok(a) = u8::from_str_radix(&r("bEndpointAddress"), 16) {
                v.push((a, usize::from_str_radix(&r("wMaxPacketSize"), 16).unwrap_or(64)));
            }
        }
    }
    v.sort();
    v
}

/// One usbmon event (the 48-byte binary header and its data).
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub kind: u8,
    pub xfer: u8,
    pub ep: u8,
    pub dev: u8,
    pub bus: u16,
    pub setup: Option<[u8; 8]>,
    pub status: i32,
    pub data: Vec<u8>,
}

pub const HDR: usize = 48;

pub fn parse_header(h: &[u8; HDR]) -> (Event, usize) {
    let len_cap = u32::from_le_bytes([h[36], h[37], h[38], h[39]]) as usize;
    let mut setup = [0u8; 8];
    setup.copy_from_slice(&h[40..48]);
    let e = Event {
        kind: h[8],
        xfer: h[9],
        ep: h[10],
        dev: h[11],
        bus: u16::from_le_bytes([h[12], h[13]]),
        setup: if h[14] == 0 { Some(setup) } else { None },
        status: i32::from_le_bytes([h[28], h[29], h[30], h[31]]),
        data: Vec::new(),
    };
    (e, len_cap)
}

/// What an event means for the serial line.
#[derive(Debug, PartialEq)]
pub enum Seen {
    /// Device -> computer
    Rx(Vec<u8>),
    /// Computer (the other program) -> device
    Tx(Vec<u8>),
    Baud(u32),
}

pub fn decode(u: &UsbTty, e: &Event) -> Option<Seen> {
    if e.dev != u.dev || e.bus != u.bus {
        return None;
    }
    const BULK: u8 = 3;
    const CTRL: u8 = 2;
    if e.xfer == BULK && e.ep == u.ep_in && e.kind == b'C' && e.status == 0 && !e.data.is_empty() {
        let d = if u.driver == "ftdi_sio" { strip_ftdi(&e.data, u.mps_in) } else { e.data.clone() };
        return (!d.is_empty()).then_some(Seen::Rx(d));
    }
    if e.xfer == BULK && e.ep == u.ep_out && e.kind == b'S' && !e.data.is_empty() {
        return Some(Seen::Tx(e.data.clone()));
    }
    if e.xfer == CTRL && e.kind == b'S' {
        let s = e.setup?;
        return baud_from_setup(u, &s, &e.data).map(Seen::Baud);
    }
    None
}

/// FTDI chips put two status bytes in front of every USB packet they send.
fn strip_ftdi(d: &[u8], mps: usize) -> Vec<u8> {
    d.chunks(mps).flat_map(|c| c.iter().skip(2).copied()).collect()
}

fn baud_from_setup(u: &UsbTty, s: &[u8; 8], data: &[u8]) -> Option<u32> {
    let (rt, req) = (s[0], s[1]);
    let value = u16::from_le_bytes([s[2], s[3]]);
    let index = u16::from_le_bytes([s[4], s[5]]);
    let le32 = |d: &[u8]| (d.len() >= 4).then(|| u32::from_le_bytes([d[0], d[1], d[2], d[3]]));
    match (rt, req) {
        // CDC ACM, PL2303: SET_LINE_CODING
        (0x21, 0x20) => le32(data),
        // CP210x: SET_BAUDRATE / SET_BAUDDIV
        (0x41, 0x1e) => le32(data),
        (0x41, 0x01) if value != 0 => Some(3_686_400 / value as u32),
        // FTDI: SET_BAUDRATE
        (0x40, 0x03) if u.driver == "ftdi_sio" => {
            let idx = if u.multi { index >> 8 } else { index };
            const FRAC: [f64; 8] = [0.0, 0.5, 0.25, 0.125, 0.375, 0.625, 0.75, 0.875];
            let code = ((value >> 14) | ((idx & 1) << 2)) as usize;
            let int = (value & 0x3fff) as f64;
            let hclk = idx & 2 != 0;
            let div = int + FRAC[code];
            if !hclk && div == 0.0 {
                return Some(3_000_000);
            }
            if !hclk && div == 1.0 {
                return Some(2_000_000);
            }
            let base = if hclk { 12_000_000.0 } else { 3_000_000.0 };
            (div > 0.0).then(|| standard((base / div).round() as u32))
        }
        _ => None,
    }
}

/// FTDI dividers give 115385 for 115200: show the usual rate when it is within 3 %.
fn standard(b: u32) -> u32 {
    const STD: [u32; 22] = [300, 600, 1200, 2400, 4800, 9600, 14400, 19200, 28800, 38400, 57600, 76800, 115200, 230400, 250000, 460800, 500000, 921600, 1000000, 1500000, 2000000, 3000000];
    STD.iter().copied().find(|s| (*s as f64 - b as f64).abs() <= *s as f64 * 0.03).unwrap_or(b)
}

/// Explain why sniffing cannot start, with what to do.
fn open_error(bus: u16, port: &str, e: &std::io::Error) -> String {
    let dev = format!("/dev/usbmon{bus}");
    match e.kind() {
        std::io::ErrorKind::NotFound => format!("{dev} is missing: load usbmon once with  sudo modprobe usbmon"),
        std::io::ErrorKind::PermissionDenied => format!(
            "{dev}: permission denied. Run  sudo {} --sniff {port}  or allow yourself until the next reboot:  sudo setfacl -m u:$USER:r {dev}",
            // sudo does not search ~/.local/bin: name this program by its full path.
            std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "autocom".into())
        ),
        _ => format!("{dev}: {e}"),
    }
}

/// Start sniffing `spec`. Data arrives as Rx (device) and Sniffed (other program) events.
pub fn spawn(spec: String, events: Sender<AppEvent>) -> PortHandle {
    let (hi_tx, hi_rx) = crossbeam_channel::unbounded::<PortCmd>();
    let (lo_tx, _lo_rx) = crossbeam_channel::unbounded::<Vec<u8>>();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop2 = stop.clone();
    let emit = move |ev: &Sender<AppEvent>, e: PortEvent| {
        let _ = ev.send(AppEvent::Port(e));
    };
    let ev = events.clone();
    std::thread::Builder::new()
        .name("sniff".into())
        .spawn(move || {
            let path = crate::port::resolve(&spec).unwrap_or_else(|| spec.clone());
            // AUTOCOM_SNIFF_ROOT: a folder standing in for / (tests with a recorded capture).
            let root = std::env::var_os("AUTOCOM_SNIFF_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
            let u = match usb_tty(&root.join("sys"), &path) {
                Ok(u) => u,
                Err(e) => {
                    emit(&ev, PortEvent::Error(format!("sniff: {e}")));
                    emit(&ev, PortEvent::Closed { reason: "nothing to sniff".into() });
                    return;
                }
            };
            let dev = root.join(format!("dev/usbmon{}", u.bus));
            let file = match std::fs::File::open(&dev) {
                Ok(f) => f,
                Err(e) => {
                    emit(&ev, PortEvent::Error(format!("sniff: {}", open_error(u.bus, &spec, &e))));
                    emit(&ev, PortEvent::Closed { reason: "cannot sniff".into() });
                    return;
                }
            };
            emit(&ev, PortEvent::Opened { name: format!("{path} (sniff)"), baud: 0, gen: 0 });
            let r = run(file, &u, &ev, &stop2);
            emit(&ev, PortEvent::Closed { reason: r });
        })
        .expect("spawn sniff thread");
    std::thread::Builder::new()
        .name("sniff-cmd".into())
        .spawn(move || {
            while let Ok(c) = hi_rx.recv() {
                if matches!(c, PortCmd::Quit) {
                    break;
                }
            }
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .expect("spawn sniff thread");
    PortHandle { hi: hi_tx, lo: lo_tx }
}

/// Read events until stopped. Returns why it ended.
pub fn run(mut file: impl std::io::Read + AsFd, u: &UsbTty, ev: &Sender<AppEvent>, stop: &std::sync::atomic::AtomicBool) -> String {
    let mut hdr = [0u8; HDR];
    loop {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return "sniffing stopped".into();
        }
        if !readable(&file) {
            continue;
        }
        if let Err(e) = file.read_exact(&mut hdr) {
            return format!("usbmon: {e}");
        }
        let (mut e, n) = parse_header(&hdr);
        e.data = vec![0u8; n];
        if let Err(err) = file.read_exact(&mut e.data) {
            return format!("usbmon: {err}");
        }
        let t = Instant::now();
        match decode(u, &e) {
            Some(Seen::Rx(d)) => {
                let _ = ev.send(AppEvent::Port(PortEvent::Rx { t, gen: 0, data: d }));
            }
            Some(Seen::Tx(d)) => {
                let _ = ev.send(AppEvent::Port(PortEvent::Sniffed { t, data: d }));
            }
            Some(Seen::Baud(b)) => {
                let _ = ev.send(AppEvent::Port(PortEvent::BaudApplied { baud: b, gen: 0 }));
            }
            None => {
                // The adapter went away?
                if e.dev == u.dev && e.bus == u.bus && e.kind == b'E' {
                    return "the adapter reported an error (unplugged?)".into();
                }
            }
        }
    }
}

#[cfg(unix)]
pub use std::os::fd::AsFd;
#[cfg(not(unix))]
pub trait AsFd {}
#[cfg(not(unix))]
impl<T> AsFd for T {}

/// Wait up to 200 ms for data, so a stop request is noticed on a quiet bus.
fn readable(f: &impl AsFd) -> bool {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd { fd: f.as_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut p, 1, 200) };
        r > 0
    }
    #[cfg(not(unix))]
    {
        let _ = f;
        true
    }
}

pub fn supported() -> bool {
    cfg!(target_os = "linux")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn fake_sys(root: &Path, driver: &str, cdc: bool) -> PathBuf {
        let usb = root.join("devices/pci0000:00/usb1/1-2");
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::write(usb.join("busnum"), "1\n").unwrap();
        std::fs::write(usb.join("devnum"), "5\n").unwrap();
        let if0 = usb.join("1-2:1.0");
        let ep = |iface: &Path, a: &str, mps: &str| {
            let d = iface.join(format!("ep_{a}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("bEndpointAddress"), format!("{a}\n")).unwrap();
            std::fs::write(d.join("bmAttributes"), "02\n").unwrap();
            std::fs::write(d.join("wMaxPacketSize"), format!("{mps}\n")).unwrap();
        };
        std::fs::create_dir_all(&if0).unwrap();
        std::fs::write(if0.join("bInterfaceNumber"), "00\n").unwrap();
        let drv = root.join("bus/usb/drivers").join(driver);
        std::fs::create_dir_all(&drv).unwrap();
        std::os::unix::fs::symlink(&drv, if0.join("driver")).unwrap();
        let tty_dir = if cdc {
            let if1 = usb.join("1-2:1.1");
            std::fs::create_dir_all(&if1).unwrap();
            std::fs::write(if1.join("bInterfaceNumber"), "01\n").unwrap();
            std::fs::write(if1.join("bInterfaceClass"), "0a\n").unwrap();
            ep(&if1, "82", "0040");
            ep(&if1, "02", "0040");
            if0.join("tty/ttyACM0")
        } else {
            ep(&if0, "81", "0040");
            ep(&if0, "02", "0040");
            if0.join("ttyUSB0/tty/ttyUSB0")
        };
        std::fs::create_dir_all(&tty_dir).unwrap();
        let name = tty_dir.file_name().unwrap().to_owned();
        let class = root.join("class/tty").join(&name);
        std::fs::create_dir_all(&class).unwrap();
        // device -> the port device (usb-serial) or the interface (cdc_acm)
        let target = if cdc { if0.clone() } else { if0.join("ttyUSB0") };
        std::os::unix::fs::symlink(&target, class.join("device")).unwrap();
        // a "/dev" node for canonicalize
        let devn = root.join("dev").join(&name);
        std::fs::create_dir_all(root.join("dev")).unwrap();
        std::fs::write(&devn, "").unwrap();
        devn
    }

    fn header(kind: u8, xfer: u8, ep: u8, dev: u8, setup: Option<[u8; 8]>, data: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; HDR];
        h[8] = kind;
        h[9] = xfer;
        h[10] = ep;
        h[11] = dev;
        h[12..14].copy_from_slice(&1u16.to_le_bytes());
        h[14] = if setup.is_some() { 0 } else { b'-' };
        h[32..36].copy_from_slice(&(data.len() as u32).to_le_bytes());
        h[36..40].copy_from_slice(&(data.len() as u32).to_le_bytes());
        if let Some(s) = setup {
            h[40..48].copy_from_slice(&s);
        }
        h.extend_from_slice(data);
        h
    }

    #[test]
    fn finds_ftdi_and_cdc_endpoints() {
        let root = std::env::temp_dir().join(format!("autocom-sniff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dev = fake_sys(&root.join("a"), "ftdi_sio", false);
        let u = usb_tty(&root.join("a"), dev.to_str().unwrap()).unwrap();
        assert_eq!((u.bus, u.dev, u.ep_in, u.ep_out, u.mps_in, u.driver.as_str()), (1, 5, 0x81, 0x02, 64, "ftdi_sio"));
        let dev = fake_sys(&root.join("b"), "cdc_acm", true);
        let u = usb_tty(&root.join("b"), dev.to_str().unwrap()).unwrap();
        assert_eq!((u.ep_in, u.ep_out, u.driver.as_str()), (0x82, 0x02, "cdc_acm"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn decodes_a_capture() {
        let u = UsbTty { tty: "ttyUSB0".into(), bus: 1, dev: 5, driver: "ftdi_sio".into(), ep_in: 0x81, mps_in: 64, ep_out: 0x02, multi: false };
        let mut cap = Vec::new();
        // FTDI: two status bytes per 64-byte packet
        let mut rx = vec![0x01, 0x60];
        rx.extend(std::iter::repeat_n(b'a', 62));
        rx.extend([0x01, 0x60, b'b', b'\n']);
        cap.extend(header(b'C', 3, 0x81, 5, None, &rx));
        cap.extend(header(b'S', 3, 0x02, 5, None, b"help\r"));
        cap.extend(header(b'S', 3, 0x02, 9, None, b"other device"));
        // SET_BAUDRATE 115200: divisor 26 (0x1a), no fraction
        cap.extend(header(b'S', 2, 0x00, 5, Some([0x40, 0x03, 0x1a, 0x00, 0x00, 0x00, 0, 0]), &[]));
        // 460800: 6.5 -> value 0x4006 (code 1 = 0.5)
        cap.extend(header(b'S', 2, 0x00, 5, Some([0x40, 0x03, 0x06, 0x40, 0x00, 0x00, 0, 0]), &[]));
        let (tx, rxc) = crossbeam_channel::unbounded();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let path = std::env::temp_dir().join(format!("autocom-cap-{}.bin", std::process::id()));
        std::fs::write(&path, &cap).unwrap();
        let why = run(std::fs::File::open(&path).unwrap(), &u, &tx, &stop);
        let _ = std::fs::remove_file(&path);
        assert!(why.contains("usbmon"), "{why}");
        let got: Vec<String> = rxc
            .try_iter()
            .map(|e| match e {
                AppEvent::Port(PortEvent::Rx { data, .. }) => format!("rx {}", String::from_utf8_lossy(&data)),
                AppEvent::Port(PortEvent::Sniffed { data, .. }) => format!("tx {}", String::from_utf8_lossy(&data)),
                AppEvent::Port(PortEvent::BaudApplied { baud, .. }) => format!("baud {baud}"),
                _ => "?".into(),
            })
            .collect();
        assert_eq!(got, vec![format!("rx {}b\n", "a".repeat(62)), "tx help\r".into(), "baud 115200".into(), "baud 460800".into()]);
    }

    #[test]
    fn cdc_and_cp210x_baud() {
        let mut u = UsbTty { tty: "ttyACM0".into(), bus: 1, dev: 5, driver: "cdc_acm".into(), ep_in: 0x82, mps_in: 64, ep_out: 0x02, multi: false };
        let e = Event { kind: b'S', xfer: 2, ep: 0, dev: 5, bus: 1, setup: Some([0x21, 0x20, 0, 0, 0, 0, 7, 0]), status: 0, data: vec![0x00, 0x08, 0x07, 0x00, 0, 0, 8] };
        assert_eq!(decode(&u, &e), Some(Seen::Baud(460800)));
        u.driver = "cp210x".into();
        let e = Event { setup: Some([0x41, 0x1e, 0, 0, 0, 0, 4, 0]), data: 115200u32.to_le_bytes().to_vec(), ..e };
        assert_eq!(decode(&u, &e), Some(Seen::Baud(115200)));
    }
}
