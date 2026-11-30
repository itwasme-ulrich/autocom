//! Panes: several autocom windows side by side in one terminal, one port each.
//!
//! Every pane runs its own autocom in a pseudo terminal; this view draws them next to each
//! other. The mouse works by default: click a pane to type into it, drag a border to resize,
//! use the buttons on the top bar, wheel to scroll, drag to select and copy. Keys: Alt+arrows
//! move between panes, Alt+\ and Alt+- split, Alt+x closes, Alt+z zooms.

use crate::termio::{self, Modes};
use anyhow::{Context, Result};
use crossbeam_channel::{unbounded, Receiver, Sender};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dir {
    /// Side by side (a divider from top to bottom)
    Right,
    /// One above the other
    Down,
}

enum Node {
    Leaf(usize),
    Split { dir: Dir, ratio: f32, a: Box<Node>, b: Box<Node> },
}

impl Node {
    fn split(&mut self, id: usize, dir: Dir, new: usize) -> bool {
        match self {
            Node::Leaf(x) if *x == id => {
                *self = Node::Split { dir, ratio: 0.5, a: Box::new(Node::Leaf(id)), b: Box::new(Node::Leaf(new)) };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(id, dir, new) || b.split(id, dir, new),
        }
    }

    /// The tree without pane `id` (None when it was the last one).
    fn remove(self, id: usize) -> Option<Node> {
        match self {
            Node::Leaf(x) if x == id => None,
            Node::Leaf(x) => Some(Node::Leaf(x)),
            Node::Split { dir, ratio, a, b } => match (a.remove(id), b.remove(id)) {
                (Some(a), Some(b)) => Some(Node::Split { dir, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    fn at(&mut self, path: &[u8]) -> Option<&mut Node> {
        match (path.split_first(), self) {
            (None, n) => Some(n),
            (Some((0, rest)), Node::Split { a, .. }) => a.at(rest),
            (Some((_, rest)), Node::Split { b, .. }) => b.at(rest),
            _ => None,
        }
    }

    fn count(&self) -> usize {
        match self {
            Node::Leaf(_) => 1,
            Node::Split { a, b, .. } => a.count() + b.count(),
        }
    }
}

/// A divider that can be dragged: the split's path in the tree and its area.
struct Divider {
    path: Vec<u8>,
    dir: Dir,
    /// The split's whole area (the ratio is measured in it)
    area: Rect,
    /// Where the divider is: column (Right) or row (Down)
    at: u16,
}

fn split_rect(r: Rect, dir: Dir, ratio: f32) -> (Rect, Rect) {
    match dir {
        Dir::Right => {
            let w = ((r.width as f32 * ratio).round() as u16).clamp(1.min(r.width), r.width.saturating_sub(1));
            (Rect { width: w, ..r }, Rect { x: r.x + w, width: r.width - w, ..r })
        }
        Dir::Down => {
            let h = ((r.height as f32 * ratio).round() as u16).clamp(1.min(r.height), r.height.saturating_sub(1));
            (Rect { height: h, ..r }, Rect { y: r.y + h, height: r.height - h, ..r })
        }
    }
}

fn layout(n: &Node, r: Rect, path: &mut Vec<u8>, panes: &mut Vec<(usize, Rect)>, divs: &mut Vec<Divider>) {
    match n {
        Node::Leaf(id) => panes.push((*id, r)),
        Node::Split { dir, ratio, a, b } => {
            let (ra, rb) = split_rect(r, *dir, *ratio);
            divs.push(Divider { path: path.clone(), dir: *dir, area: r, at: if *dir == Dir::Right { rb.x } else { rb.y } });
            path.push(0);
            layout(a, ra, path, panes, divs);
            path.pop();
            path.push(1);
            layout(b, rb, path, panes, divs);
            path.pop();
        }
    }
}

struct Cb {
    title: Option<String>,
    detach: bool,
    clipboard: Option<Vec<u8>>,
    /// The program asked for a new pane next to it (Ctrl-T | inside a pane)
    split: Option<Dir>,
}

impl vt100::Callbacks for Cb {
    fn set_window_title(&mut self, _: &mut vt100::Screen, t: &[u8]) {
        self.title = Some(String::from_utf8_lossy(t).into_owned());
    }
    fn copy_to_clipboard(&mut self, _: &mut vt100::Screen, _ty: &[u8], data: &[u8]) {
        self.clipboard = Some(data.to_vec());
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        if params.first() != Some(&&b"7766"[..]) {
            return;
        }
        match params.get(1).copied() {
            Some(b"detach") => self.detach = true,
            Some(b"split") => self.split = Some(if params.get(2) == Some(&&b"down"[..]) { Dir::Down } else { Dir::Right }),
            _ => {}
        }
    }
}

struct Pane {
    id: usize,
    parser: vt100::Parser<Cb>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    killer: Box<dyn portable_pty::ChildKiller + Send + Sync>,
    title: String,
    /// Inner size given to the program
    size: (u16, u16),
    /// Lines scrolled back (only for programs that do not use the mouse themselves)
    scroll: usize,
}

impl Pane {
    fn modes(&self) -> Modes {
        let s = self.parser.screen();
        use vt100::{MouseProtocolEncoding as E, MouseProtocolMode as M};
        Modes {
            app_cursor: s.application_cursor(),
            bracketed_paste: s.bracketed_paste(),
            mouse: match s.mouse_protocol_mode() {
                M::None => 0,
                M::Press | M::PressRelease => 1000,
                M::ButtonMotion => 1002,
                M::AnyMotion => 1003,
            },
            mouse_sgr: s.mouse_protocol_encoding() == E::Sgr,
        }
    }

    fn send(&mut self, b: &[u8]) {
        if !b.is_empty() {
            let _ = self.writer.write_all(b);
            let _ = self.writer.flush();
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(2), cols.max(2));
        if (rows, cols) == self.size {
            return;
        }
        self.size = (rows, cols);
        self.parser.screen_mut().set_size(nz(rows), nz(cols));
        let _ = self.master.resize(portable_pty::PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    }
}

fn nz(v: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(v.max(2)).unwrap_or(std::num::NonZeroU16::MIN)
}

enum Msg {
    Term(Event),
    Out(usize, Vec<u8>),
    Ended(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Button {
    SplitRight,
    SplitDown,
    Close,
    Zoom,
    Detach,
    Help,
}

/// A selection in a pane, in the pane's own cells (row, col), from its view at the time.
#[derive(Clone, Copy)]
struct Sel {
    pane: usize,
    a: (u16, u16),
    b: (u16, u16),
}

enum Ask {
    Close(usize),
    Quit,
}

struct Mux {
    panes: Vec<Pane>,
    tree: Option<Node>,
    focus: usize,
    zoom: bool,
    next_id: usize,
    tx: Sender<Msg>,
    /// Arguments for a new pane's autocom (without a port: it asks)
    base_args: Vec<OsString>,
    rects: Vec<(usize, Rect)>,
    divs: Vec<Divider>,
    buttons: Vec<(u16, u16, Button)>,
    drag: Option<usize>,
    sel: Option<Sel>,
    selecting: bool,
    msg: Option<(String, Instant)>,
    ask: Option<Ask>,
    help: bool,
    dirty: bool,
    quit: bool,
    title_last: String,
}

const BAR_KEYS: &str = "Alt+←↑↓→ move  Alt+\\ Alt+- split  Alt+x close  Alt+z zoom  Alt+? help";

impl Mux {
    fn spawn(&mut self, args: &[OsString], rows: u16, cols: u16) -> Result<usize> {
        let id = self.next_id;
        self.next_id += 1;
        let pty = portable_pty::native_pty_system();
        let pair = pty.openpty(portable_pty::PtySize { rows: rows.max(2), cols: cols.max(2), pixel_width: 0, pixel_height: 0 }).map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut cb = portable_pty::CommandBuilder::new(std::env::current_exe()?);
        cb.args(args);
        cb.env("AUTOCOM_PANE", id.to_string());
        if std::env::var_os("TERM").is_none() {
            cb.env("TERM", "xterm-256color");
        }
        if let Ok(d) = std::env::current_dir() {
            cb.cwd(d);
        }
        let mut child = pair.slave.spawn_command(cb).map_err(|e| anyhow::anyhow!("{e}"))?;
        drop(pair.slave);
        let killer = child.clone_killer();
        let mut reader = pair.master.try_clone_reader().map_err(|e| anyhow::anyhow!("{e}"))?;
        let writer = pair.master.take_writer().map_err(|e| anyhow::anyhow!("{e}"))?;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 65536];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(Msg::Out(id, buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            let _ = tx.send(Msg::Ended(id));
        });
        self.panes.push(Pane {
            id,
            parser: vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 3000, Cb { title: None, detach: false, clipboard: None, split: None }),
            writer,
            master: pair.master,
            killer,
            title: "new pane".to_string(),
            size: (rows.max(2), cols.max(2)),
            scroll: 0,
        });
        Ok(id)
    }

    fn pane(&mut self, id: usize) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }

    fn flash(&mut self, s: &str) {
        self.msg = Some((s.to_string(), Instant::now()));
        self.dirty = true;
    }

    fn split(&mut self, dir: Dir) {
        let Some(r) = self.rects.iter().find(|(id, _)| *id == self.focus).map(|x| x.1) else { return };
        let (ra, rb) = split_rect(r, dir, 0.5);
        if (dir == Dir::Right && ra.width.min(rb.width) < 20) || (dir == Dir::Down && ra.height.min(rb.height) < 6) {
            self.flash("not enough room to split this pane");
            return;
        }
        let args = self.base_args.clone();
        match self.spawn(&args, rb.height.saturating_sub(2), rb.width.saturating_sub(2)) {
            Ok(id) => {
                if let Some(t) = self.tree.as_mut() {
                    t.split(self.focus, dir, id);
                }
                self.focus = id;
                self.zoom = false;
                self.flash("new pane: choose its port");
            }
            Err(e) => self.flash(&format!("could not start a pane: {e:#}")),
        }
        self.dirty = true;
    }

    fn close(&mut self, id: usize) {
        if let Some(p) = self.pane(id) {
            let _ = p.killer.kill();
        }
        self.remove(id);
    }

    fn remove(&mut self, id: usize) {
        self.panes.retain(|p| p.id != id);
        self.tree = self.tree.take().and_then(|t| t.remove(id));
        if self.focus == id {
            self.focus = self.panes.first().map(|p| p.id).unwrap_or(0);
        }
        if self.panes.is_empty() {
            self.quit = true;
        }
        if self.sel.is_some_and(|s| s.pane == id) {
            self.sel = None;
        }
        self.dirty = true;
    }

    /// The pane next to the focused one in a direction.
    fn neighbour(&self, dx: i32, dy: i32) -> Option<usize> {
        let (_, r) = *self.rects.iter().find(|(id, _)| *id == self.focus)?;
        let (cx, cy) = (r.x as i32 + r.width as i32 / 2, r.y as i32 + r.height as i32 / 2);
        self.rects
            .iter()
            .filter(|(id, _)| *id != self.focus)
            .filter(|(_, o)| {
                let overlap_y = (o.y as i32) < (r.y + r.height) as i32 && (o.y + o.height) as i32 > r.y as i32;
                let overlap_x = (o.x as i32) < (r.x + r.width) as i32 && (o.x + o.width) as i32 > r.x as i32;
                match (dx, dy) {
                    (1, _) => o.x >= r.x + r.width && overlap_y,
                    (-1, _) => o.x + o.width <= r.x && overlap_y,
                    (_, 1) => o.y >= r.y + r.height && overlap_x,
                    _ => o.y + o.height <= r.y && overlap_x,
                }
            })
            .min_by_key(|(_, o)| {
                let (ox, oy) = (o.x as i32 + o.width as i32 / 2, o.y as i32 + o.height as i32 / 2);
                (ox - cx).abs() + (oy - cy).abs()
            })
            .map(|x| x.0)
    }

    fn resize_focused(&mut self, dx: i32, dy: i32) {
        // Move the nearest divider on that side of the focused pane.
        let Some((_, r)) = self.rects.iter().find(|(id, _)| *id == self.focus).copied() else { return };
        let want = if dx != 0 { Dir::Right } else { Dir::Down };
        let edge = |d: &Divider| -> bool {
            match want {
                Dir::Right => (d.at == r.x + r.width || d.at == r.x) && d.area.y <= r.y && d.area.y + d.area.height >= r.y + r.height,
                Dir::Down => (d.at == r.y + r.height || d.at == r.y) && d.area.x <= r.x && d.area.x + d.area.width >= r.x + r.width,
            }
        };
        let Some(i) = self.divs.iter().position(|d| d.dir == want && edge(d)) else { return };
        let d = &self.divs[i];
        let (len, step) = if want == Dir::Right { (d.area.width as f32, dx as f32 * 4.0) } else { (d.area.height as f32, dy as f32 * 2.0) };
        let path = d.path.clone();
        if let Some(Node::Split { ratio, .. }) = self.tree.as_mut().and_then(|t| t.at(&path)) {
            *ratio = (*ratio + step / len.max(1.0)).clamp(0.1, 0.9);
        }
        self.dirty = true;
    }

    fn key(&mut self, k: KeyEvent) {
        if k.kind == KeyEventKind::Release {
            return;
        }
        if let Some(a) = self.ask.take() {
            if matches!(k.code, KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter) {
                match a {
                    Ask::Close(id) => self.close(id),
                    Ask::Quit => {
                        for p in &mut self.panes {
                            let _ = p.killer.kill();
                        }
                        self.quit = true;
                    }
                }
            }
            self.dirty = true;
            return;
        }
        if self.help {
            self.help = false;
            self.dirty = true;
            return;
        }
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let shift = k.modifiers.contains(KeyModifiers::SHIFT);
        if alt {
            let handled = match k.code {
                KeyCode::Left if shift => {
                    self.resize_focused(-1, 0);
                    true
                }
                KeyCode::Right if shift => {
                    self.resize_focused(1, 0);
                    true
                }
                KeyCode::Up if shift => {
                    self.resize_focused(0, -1);
                    true
                }
                KeyCode::Down if shift => {
                    self.resize_focused(0, 1);
                    true
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => {
                    let (dx, dy) = match k.code {
                        KeyCode::Left => (-1, 0),
                        KeyCode::Right => (1, 0),
                        KeyCode::Up => (0, -1),
                        _ => (0, 1),
                    };
                    if let Some(n) = self.neighbour(dx, dy) {
                        self.focus = n;
                        self.zoom = false;
                    }
                    true
                }
                KeyCode::Char('\\') | KeyCode::Char('|') => {
                    self.split(Dir::Right);
                    true
                }
                KeyCode::Char('-') | KeyCode::Char('_') => {
                    self.split(Dir::Down);
                    true
                }
                KeyCode::Char('x') => {
                    self.ask_close();
                    true
                }
                KeyCode::Char('z') => {
                    self.zoom = !self.zoom;
                    true
                }
                KeyCode::Char('q') => {
                    self.ask = Some(Ask::Quit);
                    true
                }
                KeyCode::Char('d') => {
                    self.detach();
                    true
                }
                KeyCode::Char('?') | KeyCode::Char('h') => {
                    self.help = true;
                    true
                }
                KeyCode::Char(c @ '1'..='9') => {
                    let n = c as usize - '1' as usize;
                    let mut ids = Vec::new();
                    if let Some(t) = &self.tree {
                        let mut d = Vec::new();
                        layout(t, Rect::new(0, 0, 200, 100), &mut Vec::new(), &mut ids, &mut d);
                    }
                    let ids: Vec<usize> = ids.into_iter().map(|x| x.0).collect();
                    if let Some(id) = ids.get(n) {
                        self.focus = *id;
                    }
                    true
                }
                _ => false,
            };
            if handled {
                self.dirty = true;
                return;
            }
        }
        let f = self.focus;
        if let Some(p) = self.pane(f) {
            if p.scroll > 0 {
                p.scroll = 0;
                p.parser.screen_mut().set_scrollback(0);
            }
            let m = p.modes();
            p.send(&termio::key_bytes(&k, &m));
        }
        self.sel = None;
        self.dirty = true;
    }

    fn ask_close(&mut self) {
        let f = self.focus;
        self.ask = Some(Ask::Close(f));
    }

    fn detach(&mut self) {
        if std::env::var_os(crate::session::ENV).is_some() {
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(crate::session::DETACH_OSC);
            let _ = o.flush();
        } else {
            self.flash("not in a background session: start with autocom -S --panes to be able to detach");
        }
    }

    fn button(&mut self, b: Button) {
        match b {
            Button::SplitRight => self.split(Dir::Right),
            Button::SplitDown => self.split(Dir::Down),
            Button::Close => self.ask_close(),
            Button::Zoom => self.zoom = !self.zoom,
            Button::Detach => self.detach(),
            Button::Help => self.help = !self.help,
        }
        self.dirty = true;
    }

    fn pane_at(&self, x: u16, y: u16) -> Option<(usize, Rect)> {
        self.rects.iter().find(|(_, r)| r.contains(Position { x, y })).copied()
    }

    fn mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        self.dirty = true;
        if self.help {
            if matches!(m.kind, MouseEventKind::Down(_)) {
                self.help = false;
            }
            return;
        }
        // Dragging a divider.
        if let Some(i) = self.drag {
            match m.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    let d = &self.divs[i];
                    let ratio = match d.dir {
                        Dir::Right => (x.saturating_sub(d.area.x)) as f32 / d.area.width.max(1) as f32,
                        Dir::Down => (y.saturating_sub(d.area.y)) as f32 / d.area.height.max(1) as f32,
                    };
                    let path = d.path.clone();
                    if let Some(Node::Split { ratio: r, .. }) = self.tree.as_mut().and_then(|t| t.at(&path)) {
                        *r = ratio.clamp(0.1, 0.9);
                    }
                }
                _ => self.drag = None,
            }
            return;
        }
        if matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) {
            if y == 0 {
                if let Some(b) = self.buttons.iter().find(|(a, b, _)| x >= *a && x < *b).map(|x| x.2) {
                    self.button(b);
                }
                return;
            }
            if !self.zoom {
                if let Some(i) = self.divs.iter().position(|d| match d.dir {
                    Dir::Right => (x + 1 == d.at || x == d.at) && y >= d.area.y && y < d.area.y + d.area.height,
                    Dir::Down => (y + 1 == d.at || y == d.at) && x >= d.area.x && x < d.area.x + d.area.width,
                }) {
                    self.drag = Some(i);
                    return;
                }
            }
        }
        let Some((id, r)) = self.pane_at(x, y) else { return };
        let inner = Rect { x: r.x + 1, y: r.y + 1, width: r.width.saturating_sub(2), height: r.height.saturating_sub(2) };
        let inside = inner.contains(Position { x, y });
        if matches!(m.kind, MouseEventKind::Down(_)) && self.focus != id {
            self.focus = id;
            self.sel = None;
            // The first click only chooses the pane.
            return;
        }
        let (cx, cy) = (x.saturating_sub(inner.x).min(inner.width.saturating_sub(1)), y.saturating_sub(inner.y).min(inner.height.saturating_sub(1)));
        let Some(p) = self.panes.iter_mut().find(|p| p.id == id) else { return };
        let modes = p.modes();
        // A program that asked for the mouse gets it (shift+drag still selects here).
        if modes.mouse > 0 && !m.modifiers.contains(KeyModifiers::SHIFT) && (inside || self.selecting) {
            let b = termio::mouse_bytes(&m, &modes, cx, cy);
            p.send(&b);
            return;
        }
        match m.kind {
            MouseEventKind::ScrollUp => {
                let max = p.parser.screen().scrollback_len();
                p.scroll = (p.scroll + 3).min(max);
                p.parser.screen_mut().set_scrollback(p.scroll);
                p.scroll = p.parser.screen().scrollback();
            }
            MouseEventKind::ScrollDown => {
                p.scroll = p.scroll.saturating_sub(3);
                p.parser.screen_mut().set_scrollback(p.scroll);
            }
            MouseEventKind::Down(MouseButton::Left) if inside => {
                self.sel = Some(Sel { pane: id, a: (cy, cx), b: (cy, cx) });
                self.selecting = true;
            }
            MouseEventKind::Drag(MouseButton::Left) if self.selecting => {
                if let Some(s) = self.sel.as_mut() {
                    s.b = (cy, cx);
                }
            }
            MouseEventKind::Up(MouseButton::Left) if self.selecting => {
                self.selecting = false;
                if let Some(mut s) = self.sel {
                    s.b = (cy, cx);
                    if s.a == s.b {
                        self.sel = None;
                    } else {
                        self.sel = Some(s);
                        self.copy_sel();
                    }
                }
            }
            _ => {}
        }
    }

    fn copy_sel(&mut self) {
        let Some(s) = self.sel else { return };
        let Some(p) = self.panes.iter().find(|p| p.id == s.pane) else { return };
        let (a, b) = if s.a <= s.b { (s.a, s.b) } else { (s.b, s.a) };
        let scr = p.parser.screen();
        let cols = p.size.1;
        let mut out = Vec::new();
        for row in a.0..=b.0 {
            let c0 = if row == a.0 { a.1 } else { 0 };
            let c1 = if row == b.0 { b.1 + 1 } else { cols };
            let mut line = String::new();
            for c in c0..c1.min(cols) {
                if let Some(cell) = scr.cell(row, c) {
                    if cell.is_wide_continuation() {
                        continue;
                    }
                    line.push_str(if cell.has_contents() { cell.contents() } else { " " });
                }
            }
            out.push(line.trim_end().to_string());
        }
        let text = out.join("\n");
        match crate::clipboard::copy(&text) {
            Ok(how) => self.flash(&format!("copied {} line(s) ({how})", out.len())),
            Err(e) => self.flash(&format!("copy failed: {e}")),
        }
    }

    fn output(&mut self, id: usize, data: &[u8]) {
        let mut detach = false;
        let mut clip = None;
        let mut split = None;
        if let Some(p) = self.pane(id) {
            p.parser.process(data);
            let cb = p.parser.callbacks_mut();
            if let Some(t) = cb.title.take() {
                p.title = t;
            }
            detach = std::mem::take(&mut cb.detach);
            clip = cb.clipboard.take();
            split = cb.split.take();
        }
        if let Some(d) = split {
            self.focus = id;
            self.zoom = false;
            self.split(d);
        }
        if let Some(c) = clip {
            // Pass the program's clipboard request on to the real terminal.
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(b"\x1b]52;c;");
            let _ = o.write_all(&c);
            let _ = o.write_all(b"\x07");
            let _ = o.flush();
        }
        if detach {
            self.detach();
        }
        self.dirty = true;
    }

    fn draw(&mut self, f: &mut ratatui::Frame) {
        let area = f.area();
        let bar = Rect { height: 1, ..area };
        let body = Rect { y: area.y + 1, height: area.height.saturating_sub(1), ..area };
        let mut rects = Vec::new();
        let mut divs = Vec::new();
        if let Some(t) = &self.tree {
            layout(t, body, &mut Vec::new(), &mut rects, &mut divs);
        }
        // Pane numbers follow the layout, also while one pane is zoomed.
        let order: Vec<usize> = rects.iter().map(|x| x.0).collect();
        if self.zoom {
            rects = vec![(self.focus, body)];
            divs.clear();
        }
        self.rects = rects;
        self.divs = divs;
        // Top bar with buttons.
        let accent = crate::theme::get().accent;
        let bar_st = Style::default().bg(Color::Indexed(236)).fg(Color::Gray);
        let btn = Style::default().bg(Color::Indexed(238)).fg(Color::White);
        let mut spans = vec![Span::styled(" autocom panes ", Style::default().fg(Color::Black).bg(accent).add_modifier(Modifier::BOLD)), Span::styled(" ", bar_st)];
        let mut x = 16u16;
        self.buttons.clear();
        for (label, b) in [(" ◫ Split right ", Button::SplitRight), (" ⊟ Split down ", Button::SplitDown), (" ✕ Close ", Button::Close), (if self.zoom { " ⤡ Unzoom " } else { " ⤢ Zoom " }, Button::Zoom), (" Detach ", Button::Detach), (" ? ", Button::Help)] {
            let w = unicode_width::UnicodeWidthStr::width(label) as u16;
            self.buttons.push((x, x + w, b));
            spans.push(Span::styled(label, btn));
            spans.push(Span::styled(" ", bar_st));
            x += w + 1;
        }
        let right = match (&self.ask, &self.msg) {
            (Some(Ask::Close(id)), _) => {
                let t = self.panes.iter().find(|p| p.id == *id).map(|p| p.title.clone()).unwrap_or_default();
                format!("Close pane \"{t}\" (its autocom ends)? y/n")
            }
            (Some(Ask::Quit), _) => "Close all panes and quit? y/n".into(),
            (None, Some((m, _))) => m.clone(),
            _ => BAR_KEYS.into(),
        };
        let room = (area.width as usize).saturating_sub(x as usize + 1);
        let right: String = right.chars().take(room).collect();
        let pad = room.saturating_sub(unicode_width::UnicodeWidthStr::width(right.as_str()));
        spans.push(Span::styled(" ".repeat(pad), bar_st));
        spans.push(Span::styled(right, if self.ask.is_some() { bar_st.fg(Color::LightYellow).add_modifier(Modifier::BOLD) } else { bar_st }));
        f.render_widget(Paragraph::new(Line::from(spans)).style(bar_st), bar);

        let rects = self.rects.clone();
        let mut cursor = None;
        for (id, r) in rects.iter() {
            let n = order.iter().position(|x| x == id).unwrap_or(0);
            let focused = *id == self.focus;
            let Some(p) = self.panes.iter_mut().find(|p| p.id == *id) else { continue };
            let inner = Rect { x: r.x + 1, y: r.y + 1, width: r.width.saturating_sub(2), height: r.height.saturating_sub(2) };
            p.resize(inner.height, inner.width);
            let border = if focused { Style::default().fg(accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(Color::DarkGray) };
            let mut title = format!(" {} {} ", n + 1, p.title);
            if p.scroll > 0 {
                title.push_str(&format!("[scrolled {} up] ", p.scroll));
            }
            let block = Block::default().borders(Borders::ALL).border_type(BorderType::Plain).border_style(border).title(Span::styled(title, border));
            f.render_widget(block, *r);
            render_screen(f.buffer_mut(), inner, p.parser.screen());
            if let Some(s) = self.sel.filter(|s| s.pane == *id) {
                let (a, b) = if s.a <= s.b { (s.a, s.b) } else { (s.b, s.a) };
                for row in a.0..=b.0 {
                    let c0 = if row == a.0 { a.1 } else { 0 };
                    let c1 = if row == b.0 { b.1 } else { inner.width.saturating_sub(1) };
                    for c in c0..=c1 {
                        if let Some(cell) = f.buffer_mut().cell_mut((inner.x + c, inner.y + row)) {
                            let st = cell.style().add_modifier(Modifier::REVERSED);
                            cell.set_style(st);
                        }
                    }
                }
            }
            if focused && p.scroll == 0 && !p.parser.screen().hide_cursor() {
                let (cr, cc) = p.parser.screen().cursor_position();
                if cr < inner.height && cc < inner.width {
                    cursor = Some(Position { x: inner.x + cc, y: inner.y + cr });
                }
            }
        }
        if let Some(c) = cursor {
            if !self.help {
                f.set_cursor_position(c);
            }
        }
        if self.help {
            let lines = [
                "Panes: several autocom windows in one terminal, one port each.",
                "",
                "Mouse",
                "  Click a pane            type into it",
                "  Drag a border           make panes bigger or smaller",
                "  Buttons on the top bar  split, close, zoom, detach",
                "  Wheel                   scroll back (or the pane's own scrolling)",
                "  Drag over text          select and copy (Shift+drag in a full-screen pane)",
                "",
                "Keys",
                "  Alt+← ↑ ↓ →             go to the pane on that side",
                "  Alt+1 .. Alt+9          go to pane 1 .. 9",
                "  Alt+\\   Alt+-           split right, split down (the new pane asks for a port)",
                "  Alt+Shift+← ↑ ↓ →       move the border",
                "  Alt+z                   zoom the pane (again: back)",
                "  Alt+x                   close the pane",
                "  Alt+d                   detach (background session)",
                "  Alt+q                   close all and quit",
                "",
                "Inside a pane everything is the normal autocom: Ctrl-T m menu, Ctrl-T ? help.",
                "Any key closes this help.",
            ];
            let w = lines.iter().map(|l| unicode_width::UnicodeWidthStr::width(*l)).max().unwrap_or(40) as u16 + 4;
            let h = lines.len() as u16 + 2;
            let r = Rect { x: area.width.saturating_sub(w) / 2, y: area.height.saturating_sub(h) / 2, width: w.min(area.width), height: h.min(area.height) };
            f.render_widget(ratatui::widgets::Clear, r);
            let block = Block::default().borders(Borders::ALL).border_style(Style::default().fg(accent)).title(" Panes help ");
            f.render_widget(Paragraph::new(lines.iter().map(|l| Line::from(*l)).collect::<Vec<_>>()).block(block), r);
        }
    }
}

fn color(c: vt100::Color) -> Color {
    match c {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// Copy a pane's screen into the frame.
fn render_screen(buf: &mut Buffer, area: Rect, s: &vt100::Screen) {
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(c) = s.cell(row, col) else { continue };
            let Some(out) = buf.cell_mut((area.x + col, area.y + row)) else { continue };
            if c.is_wide_continuation() {
                out.set_symbol("");
                continue;
            }
            let mut st = Style::default().fg(color(c.fgcolor())).bg(color(c.bgcolor()));
            if c.bold() {
                st = st.add_modifier(Modifier::BOLD);
            }
            if c.dim() {
                st = st.add_modifier(Modifier::DIM);
            }
            if c.italic() {
                st = st.add_modifier(Modifier::ITALIC);
            }
            if c.underline() {
                st = st.add_modifier(Modifier::UNDERLINED);
            }
            if c.inverse() {
                st = st.add_modifier(Modifier::REVERSED);
            }
            out.set_symbol(if c.has_contents() { c.contents() } else { " " });
            out.set_style(st);
        }
    }
}

/// Run the panes view: one pane per entry of `pane_args` (the arguments for its autocom),
/// `base_args` for panes added later.
/// How the first panes are laid out.
#[derive(Clone, Copy, PartialEq)]
pub enum Start {
    /// Side by side (more than three: rows)
    Grid,
    /// An existing window plus a new pane on its right / below it (the new one gets the keys)
    SplitRight,
    SplitDown,
}

pub fn run(pane_args: Vec<Vec<OsString>>, base_args: Vec<OsString>, start: Start) -> Result<()> {
    let down = start == Start::SplitDown;
    let (tx, rx): (Sender<Msg>, Receiver<Msg>) = unbounded();
    crossterm::terminal::enable_raw_mode().context("terminal raw mode")?;
    let mut out = std::io::stdout();
    crossterm::execute!(out, crossterm::terminal::EnterAlternateScreen, crossterm::event::EnableMouseCapture, crossterm::event::EnableBracketedPaste)?;
    let _ = out.write_all(b"\x1b[22;0t");
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture, crossterm::terminal::LeaveAlternateScreen, crossterm::cursor::Show);
        let _ = crossterm::terminal::disable_raw_mode();
        hook(info);
    }));
    let mut term = ratatui::Terminal::new(crate::ui::backend::QuietBackend::new())?;
    let _ = term.clear();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(ev) = crossterm::event::read() {
                if tx.send(Msg::Term(ev)).is_err() {
                    break;
                }
            }
        });
    }
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let mut mux = Mux {
        panes: Vec::new(),
        tree: None,
        focus: 0,
        zoom: false,
        next_id: 0,
        tx,
        base_args,
        rects: Vec::new(),
        divs: Vec::new(),
        buttons: Vec::new(),
        drag: None,
        sel: None,
        selecting: false,
        msg: None,
        ask: None,
        help: false,
        dirty: true,
        quit: false,
        title_last: String::new(),
    };
    // Start the panes side by side (more than three: in a grid of rows).
    let n = pane_args.len().max(1);
    let per_row = if down && n == 2 { 1 } else if n <= 3 { n } else { n.div_ceil(2) };
    let mut row_trees: Vec<Node> = Vec::new();
    for (i, args) in pane_args.iter().enumerate() {
        let w = cols / per_row as u16;
        let id = mux.spawn(args, rows.saturating_sub(3), w.saturating_sub(2))?;
        if i % per_row == 0 {
            row_trees.push(Node::Leaf(id));
        } else if let Some(last) = row_trees.last_mut() {
            let k = (i % per_row) as f32;
            let old = std::mem::replace(last, Node::Leaf(0));
            *last = Node::Split { dir: Dir::Right, ratio: k / (k + 1.0), a: Box::new(old), b: Box::new(Node::Leaf(id)) };
        }
    }
    let nrows = row_trees.len();
    let mut tree: Option<Node> = None;
    for (i, t) in row_trees.into_iter().enumerate() {
        tree = Some(match tree {
            None => t,
            Some(old) => Node::Split { dir: Dir::Down, ratio: i as f32 / (i as f32 + 1.0), a: Box::new(old), b: Box::new(t) },
        });
    }
    let _ = nrows;
    mux.tree = tree;
    mux.focus = if start == Start::Grid { mux.panes.first() } else { mux.panes.last() }.map(|p| p.id).unwrap_or(0);
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    while !mux.quit {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(m) => {
                let mut handle = |mux: &mut Mux, m: Msg| match m {
                    Msg::Term(Event::Key(k)) => mux.key(k),
                    Msg::Term(Event::Mouse(e)) => mux.mouse(e),
                    Msg::Term(Event::Paste(s)) => {
                        let f = mux.focus;
                        if let Some(p) = mux.pane(f) {
                            let m = p.modes();
                            p.send(&termio::paste_bytes(&s, &m));
                        }
                    }
                    Msg::Term(Event::Resize(..)) => {
                        let _ = term.autoresize();
                        mux.dirty = true;
                    }
                    Msg::Term(_) => {}
                    Msg::Out(id, d) => mux.output(id, &d),
                    Msg::Ended(id) => mux.remove(id),
                };
                handle(&mut mux, m);
                while let Ok(m) = rx.try_recv() {
                    handle(&mut mux, m);
                    if mux.quit {
                        break;
                    }
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
        if let Some((_, t)) = &mux.msg {
            if t.elapsed() > Duration::from_secs(4) {
                mux.msg = None;
                mux.dirty = true;
            }
        }
        if mux.dirty && last_draw.elapsed() >= Duration::from_millis(16) && !mux.quit {
            mux.dirty = false;
            last_draw = Instant::now();
            let _ = term.draw(|f| mux.draw(f));
            // The window title follows the pane in use.
            let t = mux.panes.iter().find(|p| p.id == mux.focus).map(|p| p.title.clone()).unwrap_or_default();
            let t = format!("{t} [{} panes]", mux.tree.as_ref().map(|t| t.count()).unwrap_or(0));
            if t != mux.title_last {
                let clean: String = t.chars().filter(|c| !c.is_control()).collect();
                let _ = write!(std::io::stdout(), "\x1b]0;{clean}\x07");
                let _ = std::io::stdout().flush();
                mux.title_last = t;
            }
        }
    }
    for p in &mut mux.panes {
        let _ = p.killer.kill();
    }
    let mut out = std::io::stdout();
    let _ = crossterm::execute!(out, crossterm::event::DisableMouseCapture, crossterm::event::DisableBracketedPaste, crossterm::terminal::LeaveAlternateScreen, crossterm::cursor::Show);
    let _ = out.write_all(b"\x1b[23;0t");
    let _ = out.flush();
    let _ = crossterm::terminal::disable_raw_mode();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_remove_keep_the_tree_whole() {
        let mut t = Node::Leaf(0);
        assert!(t.split(0, Dir::Right, 1));
        assert!(t.split(1, Dir::Down, 2));
        assert_eq!(t.count(), 3);
        let mut panes = Vec::new();
        let mut divs = Vec::new();
        layout(&t, Rect::new(0, 0, 100, 40), &mut Vec::new(), &mut panes, &mut divs);
        assert_eq!(panes, vec![(0, Rect::new(0, 0, 50, 40)), (1, Rect::new(50, 0, 50, 20)), (2, Rect::new(50, 20, 50, 20))]);
        assert_eq!(divs.len(), 2);
        let t = t.remove(1).unwrap();
        assert_eq!(t.count(), 2);
        let t = t.remove(0).unwrap();
        assert!(matches!(t, Node::Leaf(2)));
        assert!(t.remove(2).is_none());
    }
}
