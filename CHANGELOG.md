# Changelog

## 0.8.0 - 2026-11-30

### Added
- The port list (at start and `Ctrl-T o`) has the connection settings under the ports: baud, data/parity/stop,
  flow control, autobaud, DTR and RTS. `Tab` moves there, `←→` changes, `b` types a baud. They are used for the
  port about to open and kept in the profile.

### Fixed
- Autobaud when the device changes speed during a scan (a power cycle: boot stages at 115200 after the
  application at 460800). Each failed probe now guesses again from its own garbage, among the bauds the board
  uses, instead of walking the whole wide list while the device prints at a speed already tried.

## 0.7.2 - 2026-11-30

### Fixed
- DTR and RTS (menu Port) and triggers on/off are saved with the settings (`dtr`, `rts`, `triggers_enabled`);
  they always came back on.
- Opening a profile from the menu now also applies the history file, mouse and window title settings at once.
- A test now changes every menu setting, saves, loads and checks that each one comes back the same.

## 0.7.1 - 2026-11-30

### Fixed
- Saving the settings while a log is running now keeps logging on for the next start (it was always saved as off).
- The usbmon permission hint names autocom by its full path, since sudo does not search ~/.local/bin.

## 0.7.0 - 2026-11-28

### Added
- Port in use: autocom names the program that has it (pid, user, command line) and lists them; `k` / `K` ends
  one and autocom connects when the port is free. `:who`, menu Actions, and `autocom --who PORT` show them any
  time; the port chooser marks ports in use. Linux reads /proc, macOS uses lsof, Windows names autocom
  background sessions.
- Sniffing (Linux, USB serial adapters): `--sniff`, `:sniff`, or `s` in the port list watches a port that another
  program has open, through the kernel's USB monitor. Device data is shown as usual, the program's data as `»`
  lines, and the baud it sets is noted. Read only. `[theme] sent` sets the color of `»` lines.

## 0.6.1 - 2026-11-27

### Added
- `Ctrl-T |` / `Ctrl-T "` (menu Actions, `:pane [down]`): open a second port in a pane beside or below the current
  window. The window goes on in the first pane with its port, settings, log and screen. Inside panes the same keys
  split the current pane.
- Uninstall: `install.sh --uninstall` (`--purge` also removes settings) and `install.ps1 -Uninstall` (`-Purge`).
  Running background sessions are ended first.

### Fixed
- The serial port is released as soon as autocom stops using it, instead of when the read thread notices.
- New panes are titled "new pane" until they open a port, instead of a number that could differ from the pane's.

## 0.6.0 - 2026-11-27

### Added
- Background sessions: `autocom -S [port]` runs in the background and shows it in the terminal. Closing the
  window or `Ctrl-T D` leaves it running (port open, data received, logged, triggers); `autocom -A [name]` shows
  it again exactly as it was. `--sessions` lists sessions, `--kill NAME` ends one, `[session] background = true`
  makes it the default. Linux and Windows.
- Panes: `autocom PORT1 PORT2 ...` or `--panes` shows several autocom windows side by side, one port each.
  Mouse: click to choose a pane, drag borders, top bar buttons (split, close, zoom, detach), wheel scrolls,
  dragging copies text. Keys: `Alt+arrows`, `Alt+1..9`, `Alt+\` / `Alt+-` split, `Alt+Shift+arrows` resize,
  `Alt+z` zoom, `Alt+x` close, `Alt+q` quit. Works inside a background session.
- Mouse in the full-screen view: the wheel scrolls (scrollback, help, menus), dragging selects text and copies it
  to the clipboard (wl-copy, xclip, xsel, the system clipboard, and OSC 52). Menu > Input > Mouse.
- Timing view (`Ctrl-T T`, menu Display): each line ends with its length in bytes and the time from its first to
  its last byte; pauses inside a line are shown where they happen (`display.timing_gap_ms`, default 2 ms).
- The terminal window title shows the port and baud, and is restored on exit (`display.title`).
- History file: lines that leave the memory scrollback are kept in a private file for the whole session, so
  scrolling, search, bookmarks and saving reach back to the start (`display.disk_history`, menu Display).
- Menu: Detach, Timing, Window title, Keep all lines, Mouse.

### Fixed
- Resizing the terminal in raw mode no longer clears the screen.
- Long messages on the status bar are shortened instead of hidden.
- autocom ends cleanly (log flushed) when its terminal is closed.

## 0.5.0 - 2026-11-27

### Added
- Bookmarks: `Ctrl-T M` marks a line, `Ctrl-T [` / `]` jump between marks, `Ctrl-T B` lists them; `:mark`;
  `Alt-M` in the search bar marks the selected match. Marked lines are highlighted.
- Autoscroll on/off (`Ctrl-T Space`, `:autoscroll`, menu): pause the view without losing data.
- Wrap long lines on/off in the full-screen view (`Ctrl-T W`, `:wrap`, `display.wrap`).
- Menu section "Actions": clear the screen, bookmarks, save the scrollback, send a file, XMODEM, BREAK, reset
  pulse, reconnect, quit. `:reconnect` command.

### Fixed
- Long lists (settings menu, port list, profiles) scroll like a normal list: the view only moves when the
  selection reaches its top or bottom edge.
- Values in the settings menu line up after the longest label.

## 0.4.0 - 2026-11-27

### Added
- Split view (`Ctrl-T v`, `:split`, menu Display, `display.split`): each line's text on the left and its received
  bytes in hex on the right, row by row, scrolling together; bytes colored by kind. Works in raw mode
  (Shift+PgUp/PgDn scroll), input-line mode, with search, filters and replay.

## 0.3.0 - 2026-11-27

### Added
- Search the scrollback (`Ctrl-T /`, `Ctrl-F` in input-line mode, `:find`): text, match case, whole word, regular
  expressions and hex bytes; live results while data arrives, highlighted matches, next/previous with wrap-around,
  a list of all matches with jump-to-line.
- Line filters: `:filter`, `:hide`, `display.show_only`, `display.hide`, menu entries. Display only.
- Triggers (`[[triggers]]`, `:trigger`): send text, run a command or a program, show a note, ring the bell; once,
  cooldown and delay options; prompts without a newline are matched.
- Sending files: text with per-character and per-line pauses (`:sendfile`, `Ctrl-T f`, `:delay`), XMODEM with CRC,
  checksum and 1K blocks (`:xmodem`, `:xmodem1k`, `Ctrl-T X`). Pasting honours the pauses.
- Replay of raw logs with recorded timing (`--replay`, `--speed`, `Ctrl-T p`, `:speed`). Raw logs now get a
  `.time` file next to them.
- Session info window (`Ctrl-T S`): USB details, modem input lines, rates and peaks, line load, non-text bytes,
  quiet times, reconnects, errors, autobaud and session state.
- Board reset by pulsing DTR or RTS (`Ctrl-T R`, `:reset`, `input.reset_line`, `input.reset_ms`).
- Command prompt in raw mode (`Ctrl-T :`) with history and file name completion.
- Save the scrollback to a text file (`Ctrl-T w`, `:write`).

### Changed
- Default scrollback raised to 200 000 lines.
- The status bar shows filters, triggers, transfers and replay progress.

## 0.2.0 - 2026-11-27

### Added
- Port sharing: a TCP server (`--tcp`, all systems) and a virtual serial port (`--pty`, Linux and macOS).
  Other programs receive what the device sends and can send to it; autocom keeps showing everything and its own
  typing has priority. Menu section "Share", commands `:tcp` and `:pty`, `[share]` in profiles,
  `--share-read-only`.
- Status bar shows active sharing.

### Changed
- Popups keep a free row above the status bar and input line.
- The help window is as wide as its text (up to the terminal width).

## 0.1.0 - 2026-11-27

First release.

- Autobaud: regex markers switch at once; a text check finds the right baud in about 100-300 ms; scan order
  guided by the garbage pattern and by bauds that worked before on the port.
- Raw terminal mode and input-line mode with history, scrollback and `:` commands.
- Timestamps (time, date and time, relative, delta, custom format), silence lines, hex dump and escaped view,
  regex color rules, text and raw logs.
- Settings menu (`Ctrl-T m`), help (`Ctrl-T ?`), port chooser at start with the last port preselected.
- Settings file created on first run; profiles opened, saved and saved as from the menu.
- Colors of autocom's own text in `[theme]`; user shortcuts in `[[keys]]` (send text, run a command, run a
  program).
- Reconnect when the adapter is unplugged and plugged back.
- Install scripts for Linux and Windows; from a source folder `install.sh` installs the packages in
  `packages.txt` and Rust if needed.
