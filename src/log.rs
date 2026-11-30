//! Log files: the text log is exactly what the screen shows (colors removed);
//! the raw log holds the received bytes untouched.

use crate::ansi;
use crate::config::LogCfg;
use anyhow::{Context, Result};
use chrono::Local;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// "~/logs" -> "$HOME/logs" (or %USERPROFILE% on Windows).
pub fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")).or(if p == "~" { Some("") } else { None }) {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        if let Some(h) = home {
            return PathBuf::from(h).join(rest);
        }
    }
    PathBuf::from(p)
}

pub struct Logger {
    text: Option<BufWriter<File>>,
    raw: Option<BufWriter<File>>,
    /// Timing of the raw log: one line per chunk, "<ms since the epoch> <bytes>" (used for replay)
    times: Option<BufWriter<File>>,
    pub path: Option<PathBuf>,
    last_flush: Instant,
}

impl Default for Logger {
    fn default() -> Self {
        Self::new()
    }
}

impl Logger {
    pub fn new() -> Logger {
        Logger { text: None, raw: None, times: None, path: None, last_flush: Instant::now() }
    }

    pub fn active(&self) -> bool {
        self.text.is_some()
    }

    /// Open the log. `explicit` overrides the configured dir/file pattern.
    pub fn start(&mut self, cfg: &LogCfg, explicit: Option<&Path>) -> Result<PathBuf> {
        self.stop();
        let path = match explicit {
            Some(p) => p.to_path_buf(),
            None => {
                let name = Local::now().format(&cfg.file).to_string();
                expand_tilde(&cfg.dir).join(name)
            }
        };
        if let Some(d) = path.parent() {
            if !d.as_os_str().is_empty() {
                std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
            }
        }
        let f = OpenOptions::new().create(true).append(true).open(&path).with_context(|| format!("opening {}", path.display()))?;
        self.text = Some(BufWriter::new(f));
        if cfg.raw {
            let mut rp = path.clone().into_os_string();
            rp.push(".raw");
            let f = OpenOptions::new().create(true).append(true).open(&rp).with_context(|| format!("opening {}", rp.to_string_lossy()))?;
            self.raw = Some(BufWriter::new(f));
            rp.push(".time");
            let f = OpenOptions::new().create(true).append(true).open(&rp).with_context(|| format!("opening {}", rp.to_string_lossy()))?;
            self.times = Some(BufWriter::new(f));
        }
        self.path = Some(path.clone());
        Ok(path)
    }

    pub fn stop(&mut self) {
        if let Some(mut f) = self.text.take() {
            let _ = f.flush();
        }
        if let Some(mut f) = self.raw.take() {
            let _ = f.flush();
        }
        if let Some(mut f) = self.times.take() {
            let _ = f.flush();
        }
        self.path = None;
    }

    pub fn line(&mut self, styled: &str) {
        if let Some(f) = self.text.as_mut() {
            let plain = ansi::strip(styled);
            let _ = f.write_all(plain.as_bytes());
            let _ = f.write_all(b"\n");
        }
    }

    /// Received bytes; `t` is when they arrived.
    pub fn raw(&mut self, data: &[u8], t: Instant) {
        if let Some(f) = self.raw.as_mut() {
            let _ = f.write_all(data);
        }
        if let Some(f) = self.times.as_mut() {
            let age = Instant::now().saturating_duration_since(t);
            let ms = std::time::SystemTime::now().checked_sub(age).unwrap_or_else(std::time::SystemTime::now).duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            let _ = writeln!(f, "{ms} {}", data.len());
        }
    }

    pub fn tick(&mut self) {
        if self.last_flush.elapsed() >= Duration::from_millis(250) {
            self.last_flush = Instant::now();
            if let Some(f) = self.text.as_mut() {
                let _ = f.flush();
            }
            if let Some(f) = self.raw.as_mut() {
                let _ = f.flush();
            }
            if let Some(f) = self.times.as_mut() {
                let _ = f.flush();
            }
        }
    }
}

impl Drop for Logger {
    fn drop(&mut self) {
        self.stop();
    }
}
