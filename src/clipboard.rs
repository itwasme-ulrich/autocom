//! Copying text to the system clipboard.
//!
//! The text goes out as an OSC 52 sequence (terminals that support it put it on the clipboard,
//! also over SSH), and to the desktop clipboard: wl-copy or xclip/xsel when installed, else
//! the clipboard API directly (on Linux the text then stays available while autocom runs).

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Mutex;

static NATIVE: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

/// Put `text` on the clipboard. Returns how it was done, e.g. "wl-copy".
pub fn copy(text: &str) -> Result<&'static str, String> {
    osc52(text);
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11 = std::env::var_os("DISPLAY").is_some();
        let tools: &[(&str, &[&str], bool)] = &[
            ("wl-copy", &[], wayland),
            ("xclip", &["-selection", "clipboard"], x11),
            ("xsel", &["--clipboard", "--input"], x11),
        ];
        for (prog, args, usable) in tools {
            if *usable && pipe_to(prog, args, text) {
                return Ok(prog);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if pipe_to("pbcopy", &[], text) {
        return Ok("pbcopy");
    }
    let mut g = NATIVE.lock().map_err(|_| "clipboard busy".to_string())?;
    if g.is_none() {
        *g = Some(arboard::Clipboard::new().map_err(|e| e.to_string())?);
    }
    match g.as_mut().map(|c| c.set_text(text.to_string())) {
        Some(Ok(())) => Ok("system clipboard"),
        Some(Err(e)) => {
            *g = None;
            Err(e.to_string())
        }
        None => Err("no clipboard".into()),
    }
}

#[allow(dead_code)]
fn pipe_to(prog: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(prog).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
        return false;
    };
    let ok = child.stdin.take().map(|mut s| s.write_all(text.as_bytes()).is_ok()).unwrap_or(false);
    // xclip and wl-copy stay around to serve the clipboard; reap them in the background.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    ok
}

fn osc52(text: &str) {
    if text.len() > 100_000 {
        return;
    }
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
    }
}
