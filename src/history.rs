//! The history file: lines that leave the in-memory scrollback are kept on disk, so scrolling,
//! search, bookmarks and "save the scrollback" reach back to the start of the session.
//!
//! The file is private to this run of autocom and is removed when it ends (on Linux and macOS
//! it has no name at all once opened).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

/// Read-ahead block for sequential reads (search, saving).
const BLOCK: usize = 256 * 1024;

pub struct History {
    file: File,
    /// Start of each line's record
    index: Vec<u64>,
    /// Bytes written to the file so far
    written: u64,
    /// Records not yet written
    pending: Vec<u8>,
    /// (file offset, data) of the last block read
    block: Option<(u64, Vec<u8>)>,
}

impl History {
    pub fn new() -> std::io::Result<History> {
        let mut name = std::env::temp_dir();
        name.push(format!("autocom-history-{}-{}.bin", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
        let mut o = std::fs::OpenOptions::new();
        o.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
            o.custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        }
        let file = o.open(&name)?;
        #[cfg(unix)]
        let _ = std::fs::remove_file(&name);
        Ok(History { file, index: Vec::new(), written: 0, pending: Vec::new(), block: None })
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Size on disk (bytes).
    pub fn size(&self) -> u64 {
        self.written + self.pending.len() as u64
    }

    pub fn push(&mut self, styled: &str, bytes: &[u8]) {
        self.index.push(self.size());
        self.pending.extend_from_slice(&(styled.len() as u32).to_le_bytes());
        self.pending.extend_from_slice(styled.as_bytes());
        self.pending.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        self.pending.extend_from_slice(bytes);
        if self.pending.len() >= 64 * 1024 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        if self.file.seek(SeekFrom::Start(self.written)).is_ok() && self.file.write_all(&self.pending).is_ok() {
            self.written += self.pending.len() as u64;
        }
        self.pending.clear();
    }

    /// Line `i` (0 = oldest): its text with colors, and its received bytes.
    pub fn get(&mut self, i: usize) -> Option<(String, Vec<u8>)> {
        let start = *self.index.get(i)?;
        let end = self.index.get(i + 1).copied().unwrap_or_else(|| self.size());
        if end > self.written {
            self.flush();
        }
        let len = (end - start) as usize;
        let ok = matches!(&self.block, Some((off, d)) if start >= *off && start + len as u64 <= off + d.len() as u64);
        if !ok {
            let mut d = vec![0u8; BLOCK.max(len)];
            self.file.seek(SeekFrom::Start(start)).ok()?;
            let mut got = 0;
            while got < d.len() {
                match self.file.read(&mut d[got..]) {
                    Ok(0) => break,
                    Ok(n) => got += n,
                    Err(_) => return None,
                }
            }
            d.truncate(got);
            self.block = Some((start, d));
        }
        let (off, d) = self.block.as_ref()?;
        let rec = d.get((start - off) as usize..(start - off) as usize + len)?;
        let sl = u32::from_le_bytes(rec.get(0..4)?.try_into().ok()?) as usize;
        let styled = String::from_utf8_lossy(rec.get(4..4 + sl)?).into_owned();
        let bl = u32::from_le_bytes(rec.get(4 + sl..8 + sl)?.try_into().ok()?) as usize;
        let bytes = rec.get(8 + sl..8 + sl + bl)?.to_vec();
        Some((styled, bytes))
    }

    pub fn clear(&mut self) {
        self.index.clear();
        self.pending.clear();
        self.block = None;
        self.written = 0;
        let _ = self.file.set_len(0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lines_come_back_in_order() {
        let mut h = super::History::new().unwrap();
        for i in 0..20000 {
            h.push(&format!("\x1b[31mline {i}\x1b[0m"), &[i as u8, 1, 2]);
        }
        assert_eq!(h.len(), 20000);
        assert_eq!(h.get(0).unwrap().0, "\x1b[31mline 0\x1b[0m");
        assert_eq!(h.get(19999).unwrap(), ("\x1b[31mline 19999\x1b[0m".to_string(), vec![(19999 % 256) as u8, 1, 2]));
        assert_eq!(h.get(12345).unwrap().0, "\x1b[31mline 12345\x1b[0m");
        assert!(h.get(20000).is_none());
        h.clear();
        assert_eq!(h.len(), 0);
    }
}
