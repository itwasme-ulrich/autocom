//! Automatic baud detection for text consoles.
//!
//! Tier 1: string markers from the profile (`RESTARTING` -> 115200) switch at once.
//! Tier 2: text check. A window of bytes is scored by the share that is valid text
//!         (printable ASCII, CR/LF/TAB/ESC/BS, valid UTF-8). Too many garbage windows in a
//!         row start a scan.
//! The scan does not cycle blindly: it first tries the baud the garbage pattern points to
//! (reading k times too fast gives runs of 0x78 'x', 0x3C '<', 0xF8, 0x80, 0xE0...),
//! then bauds that worked before, then the profile list, then the wide list.
//! Silence never triggers a scan.

use crate::config::{AutobaudCfg, Marker, WIDE_SCAN};
use regex::bytes::Regex;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Switch to this baud. `lock` is true when the decision is final (marker),
    /// false when it is a probe.
    Switch { baud: u32, reason: String, lock: bool },
    /// The current baud was confirmed after a scan.
    Locked { baud: u32, reason: String },
}

enum State {
    Locked,
    /// `reguess`: probes chosen again from the garbage pattern seen on a probe (the device may have
    /// changed speed during the scan, e.g. a boot stage after a power cycle).
    Probing { queue: VecDeque<u32>, since: Instant, tried: Vec<(u32, f64)>, passes: u32, reguess: u32 },
}

pub struct Detector {
    pub cfg: AutobaudCfg,
    markers: Vec<(Regex, u32, String)>,
    pub current: u32,
    state: State,
    window: Vec<u8>,
    bad_in_row: u32,
    /// Bauds that worked before, most recent first.
    pub history: Vec<u32>,
    /// Waiting for the port to apply a switch; data is not judged meanwhile.
    pub waiting: bool,
    /// Rolling text since the last newline, for markers.
    line: Vec<u8>,
    /// No new scan before this time (after a failed scan).
    hold_until: Option<Instant>,
    pub switches: u64,
}

pub fn score(data: &[u8]) -> (f64, f64) {
    if data.is_empty() {
        return (1.0, 0.0);
    }
    let mut good = 0usize;
    let mut total = 0usize;
    for chunk in data.utf8_chunks() {
        for c in chunk.valid().chars() {
            let n = c.len_utf8();
            total += n;
            let ok = match c {
                '\t' | '\n' | '\r' | '\x1b' | '\x08' | '\x07' => true,
                c if (c as u32) < 0x20 || c == '\x7f' => false,
                c if (c as u32) >= 0x80 && (c as u32) < 0xa0 => false,
                '\u{fffd}' => false,
                _ => true,
            };
            if ok {
                good += n;
            }
        }
        total += chunk.invalid().len();
    }
    // Pattern of reading too fast: the long start bit and the 1-bits of the sender are seen as
    // several bytes made of a run of zeros followed by ones.
    const FAST: &[u8] = &[0x00, 0x80, 0xc0, 0xe0, 0xf0, 0xf8, 0xfc, 0xfe, 0xff, 0x78, 0x3c, 0x1e, 0x0f, 0x7e, 0x7c, 0x3e, 0x38, 0x70, 0x1c];
    let fast = data.iter().filter(|b| FAST.contains(b)).count();
    (good as f64 / total.max(1) as f64, fast as f64 / data.len() as f64)
}

/// Nearest known baud to `x` (within 6%), from the given lists.
fn nearest(x: f64, known: &[u32]) -> Option<u32> {
    known
        .iter()
        .copied()
        .map(|b| (b, ((b as f64) - x).abs() / x))
        .filter(|(_, d)| *d < 0.06)
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
        .map(|(b, _)| b)
}

impl Detector {
    pub fn new(cfg: AutobaudCfg, baud: u32) -> Detector {
        let mut d = Detector {
            markers: Vec::new(),
            cfg,
            current: baud,
            state: State::Locked,
            window: Vec::new(),
            bad_in_row: 0,
            history: Vec::new(),
            waiting: false,
            line: Vec::new(),
            hold_until: None,
            switches: 0,
        };
        d.set_markers(d.cfg.markers.clone());
        d
    }

    pub fn set_markers(&mut self, markers: Vec<Marker>) {
        self.markers = markers
            .iter()
            .filter_map(|m| Regex::new(&m.pattern).ok().map(|r| (r, m.baud, m.pattern.clone())))
            .collect();
        self.cfg.markers = markers;
    }

    pub fn is_scanning(&self) -> bool {
        matches!(self.state, State::Probing { .. })
    }

    /// The port is now at `baud` (after a switch, a manual change, or a reopen).
    pub fn applied(&mut self, baud: u32) {
        self.current = baud;
        self.waiting = false;
        self.window.clear();
        if let State::Probing { since, .. } = &mut self.state {
            *since = Instant::now();
        }
    }

    /// Manual baud change: stop any scan and trust the user.
    pub fn manual(&mut self, baud: u32) {
        self.state = State::Locked;
        self.bad_in_row = 0;
        self.window.clear();
        self.current = baud;
        self.remember(baud);
    }

    fn remember(&mut self, baud: u32) {
        self.history.retain(|b| *b != baud);
        self.history.insert(0, baud);
        self.history.truncate(6);
    }

    /// Bauds the garbage pattern seen at `cur` points to, most likely first.
    fn guesses(&self, cur: f64, fast: f64) -> Vec<u32> {
        let mut known: Vec<u32> = self.cfg.scan.clone();
        known.extend_from_slice(WIDE_SCAN);
        let factors: &[f64] = if fast > 0.30 { &[0.25, 0.5, 0.125, 1.0 / 3.0, 1.0 / 6.0, 2.0, 4.0] } else { &[2.0, 4.0, 0.5, 0.25, 8.0] };
        factors.iter().filter_map(|f| nearest(cur * f, &known)).collect()
    }

    fn candidates(&self, fast: f64) -> VecDeque<u32> {
        let cur = self.current as f64;
        let mut list: Vec<u32> = Vec::new();
        // Guess from the garbage pattern.
        let mut guesses = self.guesses(cur, fast);
        // Only keep guesses that this board is known to use, unless the wide scan is on.
        if !self.cfg.wide_scan {
            guesses.retain(|g| self.cfg.scan.contains(g) || self.history.contains(g));
        } else {
            guesses.retain(|g| self.cfg.scan.contains(g) || self.history.contains(g) || WIDE_SCAN[..4].contains(g));
        }
        list.extend(guesses);
        list.extend(self.history.iter().copied());
        list.extend(self.cfg.scan.iter().copied());
        if self.cfg.wide_scan {
            list.extend(WIDE_SCAN.iter().copied());
        }
        let mut seen = Vec::new();
        let mut q = VecDeque::new();
        for b in list {
            if b != self.current && !seen.contains(&b) {
                seen.push(b);
                q.push_back(b);
            }
        }
        q
    }

    /// Feed bytes received at `self.current`. Returns at most one action.
    pub fn feed(&mut self, data: &[u8], now: Instant) -> Option<Action> {
        if !self.cfg.enabled || self.waiting {
            return None;
        }
        // Tier 1: markers.
        if !self.markers.is_empty() {
            for &b in data {
                self.line.push(b);
                if b == b'\n' {
                    self.line.clear();
                }
            }
            if self.line.len() > 1024 {
                let cut = self.line.len() - 512;
                self.line.drain(..cut);
            }
            // Check the text that ended with this chunk (current line plus this chunk if it held newlines).
            let hay: Vec<u8> = if data.contains(&b'\n') { data.to_vec() } else { self.line.clone() };
            for (re, baud, pat) in &self.markers {
                if re.is_match(&hay) {
                    let (baud, pat) = (*baud, pat.clone());
                    self.line.clear();
                    if baud != self.current {
                        self.state = State::Locked;
                        self.bad_in_row = 0;
                        self.window.clear();
                        self.waiting = true;
                        self.switches += 1;
                        self.remember(baud);
                        return Some(Action::Switch { baud, reason: format!("marker '{pat}'"), lock: true });
                    }
                }
            }
        }
        // Tier 2: text check, one window at a time.
        self.window.extend_from_slice(data);
        loop {
            let need = match self.state {
                State::Locked => self.cfg.window.max(8),
                State::Probing { .. } => (self.cfg.window / 2).max(16),
            };
            if self.window.len() < need {
                return None;
            }
            let w: Vec<u8> = self.window.drain(..need).collect();
            if let Some(a) = self.judge(&w, now) {
                self.window.clear();
                return Some(a);
            }
        }
    }

    fn judge(&mut self, w: &[u8], now: Instant) -> Option<Action> {
        let (s, fast) = score(w);
        let good = s >= self.cfg.threshold;
        // While probing: the garbage seen on this probe points somewhere too. Only bauds this board uses.
        let reguess: Option<u32> = if matches!(self.state, State::Probing { reguess, .. } if reguess < 6) && !good {
            self.guesses(self.current as f64, fast).into_iter().find(|g| *g != self.current && (self.cfg.scan.contains(g) || self.history.contains(g)))
        } else {
            None
        };
        match &mut self.state {
            State::Locked => {
                if good {
                    self.bad_in_row = 0;
                    if !self.history.first().is_some_and(|b| *b == self.current) {
                        self.remember(self.current);
                    }
                    return None;
                }
                self.bad_in_row += 1;
                if self.bad_in_row < self.cfg.bad_windows.max(1) {
                    return None;
                }
                if self.hold_until.is_some_and(|h| now < h) {
                    return None;
                }
                self.bad_in_row = 0;
                let from = self.current;
                let mut queue = self.candidates(fast);
                let first = queue.pop_front()?;
                self.state = State::Probing { queue, since: now, tried: vec![(from, s)], passes: 0, reguess: 0 };
                self.waiting = true;
                self.switches += 1;
                Some(Action::Switch { baud: first, reason: format!("text {:.0}% at {from}", s * 100.0), lock: false })
            }
            State::Probing { queue, tried, passes, since, reguess: nre } => {
                if good {
                    let baud = self.current;
                    let ntried = tried.len();
                    self.state = State::Locked;
                    self.bad_in_row = 0;
                    self.hold_until = None;
                    self.remember(baud);
                    return Some(Action::Locked { baud, reason: format!("text {:.0}%, {} tried", s * 100.0, ntried) });
                }
                tried.push((self.current, s));
                let next = if let Some(g) = reguess {
                    *nre += 1;
                    queue.retain(|b| *b != g);
                    Some(g)
                } else {
                    queue.pop_front()
                };
                let next = match next {
                    Some(b) => b,
                    None => {
                        *passes += 1;
                        // Nothing fit: settle on the best one seen and wait before scanning again.
                        let best = tried.iter().copied().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap()).unwrap();
                        let pct = best.1;
                        self.state = State::Locked;
                        self.hold_until = Some(now + Duration::from_secs(3));
                        if best.0 != self.current {
                            self.waiting = true;
                            self.switches += 1;
                            return Some(Action::Switch { baud: best.0, reason: format!("no baud gave clean text, best {:.0}% (binary data? Ctrl-T a turns autobaud off)", pct * 100.0), lock: true });
                        }
                        return Some(Action::Locked { baud: best.0, reason: format!("no baud gave clean text, best {:.0}%", pct * 100.0) });
                    }
                };
                *since = now;
                self.waiting = true;
                self.switches += 1;
                Some(Action::Switch { baud: next, reason: format!("probe, text {:.0}%", s * 100.0), lock: false })
            }
        }
    }

    /// Call often. While probing, judges a short window once the probe time is up.
    pub fn tick(&mut self, now: Instant) -> Option<Action> {
        if !self.cfg.enabled || self.waiting {
            return None;
        }
        if let State::Probing { since, .. } = &self.state {
            if now.duration_since(*since) >= Duration::from_millis(self.cfg.probe_ms) && self.window.len() >= 8 {
                let w = std::mem::take(&mut self.window);
                return self.judge(&w, now);
            }
        }
        None
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.cfg.enabled = on;
        self.state = State::Locked;
        self.window.clear();
        self.bad_in_row = 0;
        self.waiting = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> AutobaudCfg {
        AutobaudCfg { markers: vec![Marker { pattern: "RESTARTING".into(), baud: 115200 }], ..Default::default() }
    }

    #[test]
    fn text_scores_high() {
        let (s, _) = score(b"[12:05:48] [tc] seq 174 op 0x11 tbl_get: status 0\r\n");
        assert!(s > 0.99);
        let (s, _) = score("Température: 25°C, état ✓\r\n".as_bytes());
        assert!(s > 0.99);
    }

    #[test]
    fn garbage_scores_low_and_fast() {
        let g = [0x78u8, 0xf8, 0x78, 0x78, 0x80, 0xf8, 0x3c, 0x78, 0xe0, 0xf8, 0x00, 0x78, 0x3c, 0xf8, 0x80, 0xf8];
        let (s, fast) = score(&g);
        assert!(s < 0.6, "{s}");
        assert!(fast > 0.9);
    }

    #[test]
    fn marker_switches() {
        let mut d = Detector::new(cfg(), 460800);
        let a = d.feed(b"\t\t ____RESTARTING____\r\n", Instant::now());
        assert!(matches!(a, Some(Action::Switch { baud: 115200, lock: true, .. })));
        assert!(d.waiting);
        d.applied(115200);
        assert_eq!(d.feed(b"RESTARTING again", Instant::now()), None);
    }

    #[test]
    fn garbage_at_4x_tries_quarter_first() {
        let mut d = Detector::new(cfg(), 460800);
        let g: Vec<u8> = (0..200).map(|i| [0x78u8, 0xf8, 0x3c, 0x80, 0xe0][i % 5]).collect();
        let now = Instant::now();
        let a = d.feed(&g, now);
        match a {
            Some(Action::Switch { baud, lock: false, .. }) => assert_eq!(baud, 115200),
            other => panic!("{other:?}"),
        }
        d.applied(115200);
        let a = d.feed(&b"boot loader v1.2 ok, checking image....\r\n".repeat(2), now);
        assert!(matches!(a, Some(Action::Locked { baud: 115200, .. })), "{a:?}");
    }

    #[test]
    fn silence_and_good_text_never_switch() {
        let mut d = Detector::new(cfg(), 115200);
        for _ in 0..50 {
            assert_eq!(d.feed(b"hello world, all fine here\r\n", Instant::now()), None);
        }
        assert_eq!(d.tick(Instant::now() + Duration::from_secs(10)), None);
    }

    #[test]
    fn scan_walks_until_clean() {
        let mut c = cfg();
        c.scan = vec![115200, 460800, 230400];
        let mut d = Detector::new(c, 9600);
        let now = Instant::now();
        let random: Vec<u8> = (0..400u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8 | 0x80).collect();
        let mut a = d.feed(&random, now);
        let mut steps = 0;
        while let Some(Action::Switch { baud, .. }) = a.clone() {
            d.applied(baud);
            steps += 1;
            a = if baud == 230400 { d.feed(&b"app running ok\r\n".repeat(4), now) } else { d.feed(&random, now) };
            assert!(steps < 30);
        }
        assert!(matches!(a, Some(Action::Locked { baud: 230400, .. })), "{a:?}");
    }

    /// Power cycle: the scan starts at one speed, the device moves to another mid-scan. The probe's own
    /// garbage points to the right baud instead of walking the whole wide list.
    #[test]
    fn device_changes_speed_during_scan() {
        let mut d = Detector::new(AutobaudCfg::default(), 460800);
        d.history = vec![460800];
        let now = Instant::now();
        let fast: Vec<u8> = (0..200).map(|i| [0x78u8, 0xf8, 0x3c, 0x80, 0xe0][i % 5]).collect();
        // 115200 data read at 460800: probe 115200
        assert!(matches!(d.feed(&fast, now), Some(Action::Switch { baud: 115200, .. })));
        d.applied(115200);
        // ... but the device is at 460800 again for a moment (slow-read garbage at 115200)
        let slow: Vec<u8> = (0..60u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8 | 0x80).collect();
        let a = d.feed(&slow, now);
        let Some(Action::Switch { baud, .. }) = a else { panic!("{a:?}") };
        assert!([230400, 460800].contains(&baud), "{baud}");
        d.applied(baud);
        // and now at 115200 (fast-read garbage at 230400/460800): back to 115200, not the wide list
        let a = d.feed(&fast, now);
        assert!(matches!(a, Some(Action::Switch { baud: 115200, .. })), "{a:?}");
        d.applied(115200);
        let a = d.feed(&b"[vsl] loader running, checking image\r\n".repeat(2), now);
        assert!(matches!(a, Some(Action::Locked { baud: 115200, .. })), "{a:?}");
    }
}
