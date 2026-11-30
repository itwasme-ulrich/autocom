//! Who has a serial port open: shown when a port is busy, so the other program can be found and ended.
//!
//! Linux: every process's open files in /proc (other users' programs are only visible to root).
//! macOS and other unix: `lsof`. Windows: only autocom background sessions can be named.

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Holder {
    pub pid: u32,
    /// Program name
    pub name: String,
    /// Full command line
    pub cmd: String,
    pub user: String,
    /// The autocom background session it belongs to
    pub session: Option<String>,
    /// Another autocom (window or pane)
    pub autocom: bool,
}

impl Holder {
    /// One line: "flasher (pid 1234, user alice): flasher --port /dev/ttyUSB0"
    pub fn describe(&self) -> String {
        let mut s = format!("{} (pid {}", self.name, self.pid);
        if !self.user.is_empty() {
            s.push_str(&format!(", user {}", self.user));
        }
        s.push(')');
        if let Some(n) = &self.session {
            s.push_str(&format!(", autocom background session \"{n}\""));
        } else if self.autocom {
            s.push_str(", another autocom window");
        }
        if !self.cmd.is_empty() && self.cmd != self.name {
            s.push_str(": ");
            s.push_str(&self.cmd);
        }
        s
    }
}

/// Is this open error the "someone else has it" kind?
pub fn is_busy_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("exclusive lock") || m.contains("resource busy") || m.contains("device or resource busy") || (cfg!(windows) && m.contains("access is denied"))
}

/// The programs that have `port` (a path, by-id link or COM name) open. Never includes this process.
pub fn find(port: &str) -> Vec<Holder> {
    let mut v = platform_find(port);
    let me = std::process::id();
    v.retain(|h| h.pid != me);
    v.sort_by_key(|h| h.pid);
    v.dedup_by_key(|h| h.pid);
    v
}

/// Holders of many ports at once (the port chooser): device path -> holders.
pub fn find_all(ports: &[String]) -> Vec<(String, Vec<Holder>)> {
    #[cfg(target_os = "linux")]
    {
        let want: Vec<(String, std::path::PathBuf)> = ports.iter().filter_map(|p| std::fs::canonicalize(p).ok().map(|c| (p.clone(), c))).collect();
        if want.is_empty() {
            return Vec::new();
        }
        let me = std::process::id();
        let mut out: Vec<(String, Vec<Holder>)> = want.iter().map(|(p, _)| (p.clone(), Vec::new())).collect();
        for (pid, target) in linux::open_files() {
            if pid == me {
                continue;
            }
            for (i, (_, c)) in want.iter().enumerate() {
                if &target == c && !out[i].1.iter().any(|h| h.pid == pid) {
                    out[i].1.push(linux::holder(pid));
                }
            }
        }
        out.retain(|(_, h)| !h.is_empty());
        out
    }
    #[cfg(not(target_os = "linux"))]
    {
        ports.iter().map(|p| (p.clone(), find(p))).filter(|(_, h)| !h.is_empty()).collect()
    }
}

/// Some programs may be hidden from us (other users' programs without root).
pub fn maybe_hidden() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() != 0 }
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// End a program: politely first (`force` = kill at once).
pub fn kill(pid: u32, force: bool) -> Result<(), String> {
    #[cfg(unix)]
    {
        let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: kill only sends a signal.
        let r = unsafe { libc::kill(pid as libc::pid_t, sig) };
        if r == 0 {
            Ok(())
        } else {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EPERM) {
                Err(format!("not allowed to end pid {pid} (another user's program): sudo kill {pid}"))
            } else {
                Err(format!("pid {pid}: {e}"))
            }
        }
    }
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("taskkill");
        c.args(["/PID", &pid.to_string()]);
        if force {
            c.arg("/F");
        }
        match c.output() {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => Err(format!("taskkill: {e}")),
        }
    }
}

/// Is the program still running?
pub fn running(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        // A finished child that nobody has waited for yet is a zombie: it no longer has any files open.
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(s) => !s.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
            Err(_) => false,
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        // SAFETY: signal 0 only checks.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }
    #[cfg(windows)]
    {
        let _ = pid;
        false
    }
}

/// Background sessions whose command names this port (works everywhere, also on Windows).
fn sessions_for(port: &str) -> Vec<Holder> {
    let base = |s: &str| Path::new(s).file_name().map(|f| f.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let want = base(port);
    let resolved = crate::port::resolve(port).map(|r| base(&r));
    crate::session::list()
        .into_iter()
        .filter(|i| {
            i.command.split_whitespace().any(|w| {
                let b = base(w);
                b == want || Some(&b) == resolved.as_ref() || crate::port::resolve(w).map(|r| base(&r)) == resolved
            })
        })
        .map(|i| Holder { pid: i.pid, name: "autocom".into(), cmd: i.command.clone(), user: String::new(), session: Some(i.name.clone()), autocom: true })
        .collect()
}

#[cfg(target_os = "linux")]
fn platform_find(port: &str) -> Vec<Holder> {
    let Ok(want) = std::fs::canonicalize(crate::port::resolve(port).unwrap_or_else(|| port.to_string())) else {
        return sessions_for(port);
    };
    let me = std::process::id();
    let mut v: Vec<Holder> = linux::open_files().into_iter().filter(|(pid, t)| *pid != me && *t == want).map(|(pid, _)| linux::holder(pid)).collect();
    if v.is_empty() {
        v = sessions_for(port);
    }
    v
}

#[cfg(all(unix, not(target_os = "linux")))]
fn platform_find(port: &str) -> Vec<Holder> {
    let path = crate::port::resolve(port).unwrap_or_else(|| port.to_string());
    let mut v = Vec::new();
    if let Ok(o) = std::process::Command::new("lsof").args(["-F", "pcL", "--", &path]).output() {
        let (mut pid, mut name, mut user) = (0u32, String::new(), String::new());
        let mut push = |pid: u32, name: &str, user: &str, v: &mut Vec<Holder>| {
            if pid != 0 {
                let cmd = std::process::Command::new("ps").args(["-o", "command=", "-p", &pid.to_string()]).output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
                let autocom = name == "autocom";
                v.push(Holder { pid, name: name.to_string(), cmd, user: user.to_string(), session: None, autocom });
            }
        };
        for l in String::from_utf8_lossy(&o.stdout).lines() {
            match l.split_at(1.min(l.len())) {
                ("p", rest) => {
                    push(pid, &name, &user, &mut v);
                    pid = rest.parse().unwrap_or(0);
                    name.clear();
                    user.clear();
                }
                ("c", rest) => name = rest.to_string(),
                ("L", rest) => user = rest.to_string(),
                _ => {}
            }
        }
        push(pid, &name, &user, &mut v);
    }
    if v.is_empty() {
        v = sessions_for(port);
    }
    v
}

#[cfg(windows)]
fn platform_find(port: &str) -> Vec<Holder> {
    sessions_for(port)
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Holder;
    use std::path::PathBuf;

    /// (pid, target) for every open file of every process we may look at.
    pub fn open_files() -> Vec<(u32, PathBuf)> {
        let mut v = Vec::new();
        let Ok(rd) = std::fs::read_dir("/proc") else { return v };
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            let Ok(fds) = std::fs::read_dir(e.path().join("fd")) else { continue };
            for fd in fds.flatten() {
                if let Ok(t) = std::fs::read_link(fd.path()) {
                    if t.starts_with("/dev/") {
                        v.push((pid, t));
                    }
                }
            }
        }
        v
    }

    pub fn holder(pid: u32) -> Holder {
        let p = PathBuf::from(format!("/proc/{pid}"));
        let name = std::fs::read_to_string(p.join("comm")).map(|s| s.trim().to_string()).unwrap_or_default();
        let cmd = std::fs::read(p.join("cmdline")).map(|b| b.split(|c| *c == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let uid = std::fs::read_to_string(p.join("status")).ok().and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|u| u.parse::<u32>().ok()));
        let user = uid.map(user_name).unwrap_or_default();
        let env = std::fs::read(p.join("environ")).unwrap_or_default();
        let mut session = None;
        let mut autocom = name == "autocom";
        for kv in env.split(|c| *c == 0) {
            if let Some(v) = kv.strip_prefix(b"AUTOCOM_SESSION=") {
                session = Some(String::from_utf8_lossy(v).into_owned());
                autocom = true;
            } else if kv.starts_with(b"AUTOCOM_PANE=") {
                autocom = true;
            }
        }
        Holder { pid, name, cmd, user, session, autocom }
    }

    fn user_name(uid: u32) -> String {
        if let Ok(p) = std::fs::read_to_string("/etc/passwd") {
            for l in p.lines() {
                let f: Vec<&str> = l.split(':').collect();
                if f.len() > 2 && f[2].parse::<u32>().ok() == Some(uid) {
                    return f[0].to_string();
                }
            }
        }
        uid.to_string()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn finds_a_child_holding_a_file() {
        // /dev/null is shared by everyone; use a pty to get a device only our child has.
        let (m, s) = {
            let mut m = 0;
            let mut s = 0;
            // SAFETY: openpty writes two fds.
            let r = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) };
            assert_eq!(r, 0);
            (m, s)
        };
        let name = std::fs::read_link(format!("/proc/self/fd/{s}")).unwrap();
        // SAFETY: closing our own copies.
        unsafe {
            libc::close(s);
        }
        let mut child = std::process::Command::new("sh").arg("-c").arg(format!("exec sleep 5 3<>{}", name.display())).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let h = super::find(name.to_str().unwrap());
        child.kill().unwrap();
        let _ = child.wait();
        // SAFETY: closing our own fd.
        unsafe {
            libc::close(m);
        }
        assert_eq!(h.len(), 1, "{h:?}");
        assert_eq!(h[0].pid, child.id());
        assert_eq!(h[0].name, "sleep");
    }

    #[test]
    fn busy_errors() {
        assert!(super::is_busy_error("/dev/ttyUSB0: Unable to acquire exclusive lock on serial port"));
        assert!(super::is_busy_error("Device or resource busy"));
        assert!(!super::is_busy_error("No such file or directory"));
    }
}
