//! Sending files: plain text (line by line, with optional pauses) and XMODEM.
//!
//! Each transfer runs in its own thread and reports through `AppEvent::Transfer`. XMODEM needs the
//! device's answers (ACK, NAK, 'C'), so while it runs the app hands it the received bytes instead of
//! showing them.

use crate::port::{PortCmd, PortHandle};
use crate::AppEvent;
use crossbeam_channel::{Receiver, Sender};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum TransferEvent {
    Progress { done: u64, total: u64 },
    Info(String),
    Done(String),
    Failed(String),
}

pub struct Transfer {
    pub what: String,
    pub cancel: Arc<AtomicBool>,
    /// Received bytes go here while an XMODEM transfer runs.
    pub tap: Option<Sender<Vec<u8>>>,
    pub done: u64,
    pub total: u64,
    pub started: Instant,
}

impl Transfer {
    pub fn percent(&self) -> u64 {
        (self.done * 100).checked_div(self.total).unwrap_or(0)
    }
}

fn report(ev: &Sender<AppEvent>, e: TransferEvent) {
    let _ = ev.send(AppEvent::Transfer(e));
}

/// Send text: each line followed by `enter`, pausing `char_ms` after every byte and `line_ms` after every
/// line. With no pauses, lines are sent as they are read.
pub fn send_text(data: Vec<u8>, enter: Vec<u8>, char_ms: u64, line_ms: u64, port: PortHandle, ev: Sender<AppEvent>, what: String) -> Transfer {
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let total = data.len() as u64;
    thread::spawn(move || {
        let text = String::from_utf8_lossy(&data).replace("\r\n", "\n");
        let lines: Vec<&str> = text.split('\n').collect();
        let n = lines.len();
        let mut done = 0u64;
        let mut last = Instant::now();
        for (i, l) in lines.iter().enumerate() {
            // A final newline does not add an empty line.
            if i + 1 == n && l.is_empty() {
                break;
            }
            let mut bytes = l.as_bytes().to_vec();
            bytes.extend_from_slice(&enter);
            if char_ms > 0 {
                for b in bytes {
                    if c.load(Ordering::SeqCst) {
                        report(&ev, TransferEvent::Failed(format!("{what}: cancelled")));
                        return;
                    }
                    let _ = port.hi.send(PortCmd::Tx(vec![b]));
                    thread::sleep(Duration::from_millis(char_ms));
                }
            } else {
                let _ = port.hi.send(PortCmd::Tx(bytes));
            }
            done += l.len() as u64 + 1;
            if line_ms > 0 {
                thread::sleep(Duration::from_millis(line_ms));
            }
            if c.load(Ordering::SeqCst) {
                report(&ev, TransferEvent::Failed(format!("{what}: cancelled")));
                return;
            }
            if last.elapsed() > Duration::from_millis(200) {
                last = Instant::now();
                report(&ev, TransferEvent::Progress { done: done.min(total), total });
            }
        }
        report(&ev, TransferEvent::Done(format!("{what}: sent {n_lines} lines, {total} bytes", n_lines = n - usize::from(text.ends_with('\n')))));
    });
    Transfer { what: String::new(), cancel, tap: None, done: 0, total, started: Instant::now() }
}

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
const PAD: u8 = 0x1a;

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// One XMODEM block: header, number, complement, data padded to `size`, CRC-16 or checksum.
pub fn block(num: u8, chunk: &[u8], size: usize, crc: bool) -> Vec<u8> {
    let mut d = chunk.to_vec();
    d.resize(size, PAD);
    let mut v = Vec::with_capacity(size + 5);
    v.push(if size == 1024 { STX } else { SOH });
    v.push(num);
    v.push(!num);
    v.extend_from_slice(&d);
    if crc {
        let c = crc16(&d);
        v.push((c >> 8) as u8);
        v.push(c as u8);
    } else {
        v.push(d.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
    }
    v
}

/// Wait for one of `want` from the receiver; other bytes are ignored (the device may print text).
fn wait_for(rx: &Receiver<Vec<u8>>, pending: &mut Vec<u8>, want: &[u8], timeout: Duration, cancel: &AtomicBool) -> Result<u8, String> {
    let end = Instant::now() + timeout;
    loop {
        if let Some(pos) = pending.iter().position(|b| want.contains(b)) {
            let b = pending[pos];
            pending.drain(..=pos);
            return Ok(b);
        }
        pending.clear();
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timeout".into());
        }
        match rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(d) => pending.extend_from_slice(&d),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(_) => return Err("stopped".into()),
        }
    }
}

/// XMODEM send (CRC-16 if the receiver asks with 'C', else checksum). `one_k` uses 1024-byte blocks.
pub fn send_xmodem(data: Vec<u8>, one_k: bool, port: PortHandle, ev: Sender<AppEvent>, what: String) -> Transfer {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tap_tx, rx) = crossbeam_channel::unbounded::<Vec<u8>>();
    let c = cancel.clone();
    let total = data.len() as u64;
    thread::spawn(move || {
        let tx = |b: Vec<u8>| {
            let _ = port.hi.send(PortCmd::Tx(b));
        };
        let abort = |msg: String| {
            let _ = port.hi.send(PortCmd::Tx(vec![CAN, CAN, CAN]));
            report(&ev, TransferEvent::Failed(format!("{what}: {msg}")));
        };
        let mut pending = Vec::new();
        report(&ev, TransferEvent::Info(format!("{what}: waiting for the receiver (start it on the device now)")));
        let start = match wait_for(&rx, &mut pending, b"C\x15\x18", Duration::from_secs(60), &c) {
            Ok(b) => b,
            Err(e) => return abort(format!("receiver did not start ({e})")),
        };
        if start == CAN {
            return report(&ev, TransferEvent::Failed(format!("{what}: cancelled by the receiver")));
        }
        let crc = start == b'C';
        let size = if one_k && crc { 1024 } else { 128 };
        report(&ev, TransferEvent::Info(format!("{what}: receiver ready, {} with {size}-byte blocks", if crc { "CRC" } else { "checksum" })));
        let mut num: u8 = 1;
        let mut off = 0usize;
        let mut last = Instant::now();
        while off < data.len() {
            let end = (off + size).min(data.len());
            // A short last part goes in a 128-byte block to save padding.
            let bsize = if size == 1024 && end - off <= 128 { 128 } else { size };
            let end = (off + bsize).min(data.len());
            let blk = block(num, &data[off..end], bsize, crc);
            let mut tries = 0;
            loop {
                tx(blk.clone());
                match wait_for(&rx, &mut pending, &[ACK, NAK, CAN], Duration::from_secs(10), &c) {
                    Ok(ACK) => break,
                    Ok(CAN) => return report(&ev, TransferEvent::Failed(format!("{what}: cancelled by the receiver"))),
                    Ok(_) | Err(_) if c.load(Ordering::SeqCst) => return abort("cancelled".into()),
                    Ok(_) | Err(_) => {
                        tries += 1;
                        if tries >= 10 {
                            return abort(format!("block {num} failed 10 times"));
                        }
                    }
                }
            }
            off = end;
            num = num.wrapping_add(1);
            if last.elapsed() > Duration::from_millis(200) {
                last = Instant::now();
                report(&ev, TransferEvent::Progress { done: off as u64, total });
            }
        }
        for _ in 0..10 {
            tx(vec![EOT]);
            if let Ok(ACK) = wait_for(&rx, &mut pending, &[ACK, NAK], Duration::from_secs(5), &c) {
                return report(&ev, TransferEvent::Done(format!("{what}: sent {total} bytes")));
            }
        }
        abort("no answer to end of transfer".into());
    });
    Transfer { what: String::new(), cancel, tap: Some(tap_tx), done: 0, total, started: Instant::now() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_block() {
        assert_eq!(crc16(b"123456789"), 0x31c3);
        let b = block(1, b"hi", 128, true);
        assert_eq!(b.len(), 133);
        assert_eq!(&b[..5], &[SOH, 1, 0xfe, b'h', b'i']);
        assert_eq!(b[5], PAD);
        let b = block(2, b"hi", 128, false);
        assert_eq!(b.len(), 132);
        assert_eq!(*b.last().unwrap(), (b'h' as u32 + b'i' as u32 + 126 * PAD as u32) as u8);
        assert_eq!(block(3, b"x", 1024, true)[0], STX);
    }
}
