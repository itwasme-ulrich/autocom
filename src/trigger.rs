//! Triggers: when the device prints matching text, run an action.
//!
//! Received bytes are assembled into lines here, independent of the display (timestamps, hex view
//! and filters do not change what triggers see). Colors are removed. Each trigger fires at most once
//! per line, and the line still being received is checked too, so a prompt such as
//! "Hit any key to stop autoboot:" works without a newline.

use crate::config::TriggerCfg;
use regex::Regex;
use std::time::{Duration, Instant};

const MAX_LINE: usize = 8192;

pub struct Trigger {
    pub cfg: TriggerCfg,
    re: Regex,
    last: Option<Instant>,
    fired_line: Option<u64>,
    pub count: u64,
}

pub struct Engine {
    pub list: Vec<Trigger>,
    pub enabled: bool,
    line: Vec<u8>,
    line_id: u64,
}

impl Engine {
    pub fn new(cfgs: &[TriggerCfg]) -> Engine {
        let mut e = Engine { list: Vec::new(), enabled: true, line: Vec::new(), line_id: 0 };
        e.set(cfgs);
        e
    }

    /// Replace the triggers (bad patterns are skipped; the settings check reports them).
    pub fn set(&mut self, cfgs: &[TriggerCfg]) {
        self.list = cfgs.iter().filter_map(|c| Regex::new(&c.pattern).ok().map(|re| Trigger { cfg: c.clone(), re, last: None, fired_line: None, count: 0 })).collect();
    }

    pub fn add(&mut self, c: TriggerCfg) -> Result<(), String> {
        let re = Regex::new(&c.pattern).map_err(|e| e.to_string().lines().last().unwrap_or("bad pattern").trim().to_string())?;
        self.list.push(Trigger { cfg: c, re, last: None, fired_line: None, count: 0 });
        Ok(())
    }

    pub fn configs(&self) -> Vec<TriggerCfg> {
        self.list.iter().map(|t| t.cfg.clone()).collect()
    }

    /// Forget "once" and cooldown state.
    pub fn reset(&mut self) {
        for t in &mut self.list {
            t.last = None;
            t.fired_line = None;
            t.count = 0;
        }
    }

    /// Feed received bytes; returns the indexes of the triggers that fire, in order.
    pub fn feed(&mut self, data: &[u8], now: Instant) -> Vec<usize> {
        let mut fired = Vec::new();
        if !self.enabled || self.list.is_empty() {
            return fired;
        }
        for &b in data {
            match b {
                b'\n' => {
                    self.check(now, &mut fired);
                    self.line.clear();
                    self.line_id += 1;
                }
                b'\r' => {}
                _ => {
                    self.line.push(b);
                    if self.line.len() >= MAX_LINE {
                        self.check(now, &mut fired);
                        self.line.clear();
                        self.line_id += 1;
                    }
                }
            }
        }
        if !self.line.is_empty() {
            self.check(now, &mut fired);
        }
        fired
    }

    fn check(&mut self, now: Instant, fired: &mut Vec<usize>) {
        let text = crate::ansi::strip(&String::from_utf8_lossy(&self.line));
        for (i, t) in self.list.iter_mut().enumerate() {
            if !t.cfg.enabled || t.fired_line == Some(self.line_id) || (t.cfg.once && t.count > 0) {
                continue;
            }
            if t.last.is_some_and(|l| now.duration_since(l) < Duration::from_secs_f64(t.cfg.cooldown.max(0.0))) {
                continue;
            }
            if t.re.is_match(&text) {
                t.fired_line = Some(self.line_id);
                t.last = Some(now);
                t.count += 1;
                fired.push(i);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tc(p: &str) -> TriggerCfg {
        TriggerCfg { pattern: p.into(), send: "x".into(), cooldown: 0.0, ..Default::default() }
    }

    #[test]
    fn once_per_line_and_partial() {
        let mut e = Engine::new(&[tc("Hit any key")]);
        let t = Instant::now();
        assert_eq!(e.feed(b"U-Boot\r\nHit any", t), Vec::<usize>::new());
        assert_eq!(e.feed(b" key to stop: 3", t), vec![0]);
        assert_eq!(e.feed(b"\x08 2\r\n", t), Vec::<usize>::new());
        assert_eq!(e.feed(b"Hit any key\r\n", t), vec![0]);
    }

    #[test]
    fn cooldown_once_colors() {
        let mut c = tc("ERR");
        c.cooldown = 10.0;
        let mut o = tc("^login:");
        o.once = true;
        let mut e = Engine::new(&[c, o]);
        let t = Instant::now();
        assert_eq!(e.feed(b"\x1b[31mERR\x1b[0m 1\n", t), vec![0]);
        assert_eq!(e.feed(b"ERR 2\n", t + Duration::from_secs(1)), Vec::<usize>::new());
        assert_eq!(e.feed(b"ERR 3\n", t + Duration::from_secs(11)), vec![0]);
        assert_eq!(e.feed(b"login: \n", t), vec![1]);
        assert_eq!(e.feed(b"login: \n", t), Vec::<usize>::new());
        e.reset();
        assert_eq!(e.feed(b"login: \n", t), vec![1]);
    }
}
