# autocom

A serial debug terminal for embedded work, for Linux and Windows. One static binary.

autocom **follows the device when its baud rate changes** (bootloader at 115200, application at 460800, ...)
and marks each change in the output:

```
[10:21:07.004] [boot] reset requested
[10:21:07.005] Rebooting...
[10:21:07.005] [AUTOBAUD: 115200] ----------------------------------------- marker 'Rebooting'
[10:21:07.061] bootloader v2.3, checking image ...
[10:21:09.410] Starting application
[10:21:09.410] [AUTOBAUD: 460800] ----------------------------------------- marker 'Starting application'
[10:21:09.470] app: heartbeat 1
```

## Features

- **Port list at start**: run `autocom` with no arguments, pick a port with the arrow keys, press Enter. Baud,
  data/parity/stop, flow control, autobaud, DTR and RTS can be set in the same list before connecting (Tab).
  The last used port is preselected and remembered.
- **Settings file created on first run** and reused next time; open or save other profiles from the menu.
- **Raw terminal**: every key goes to the port at once, Enter sends CR (configurable), output is printed as it
  arrives (prompts without a newline show up immediately), `Ctrl-C` goes to the board.
- **Input-line mode** with a separate input line (`> `), history, scrollback and `:` commands. Switch with `Ctrl-T i`.
- **Autobaud**: string markers switch at once without losing a byte; without markers a text check spots garbage and
  finds the right baud in about 100–300 ms. Silence never triggers a scan. `Ctrl-T a` turns it off for binary data.
- **Timestamps**: off, local time, date+time, relative (since start), delta (since the previous line), or your own
  strftime format. Stamped when the first byte of a line arrives.
- **Silence lines**: `---- silence 3.214 s ----` after a configurable gap.
- **Hex**: `dump` (hex left, ASCII right, 16 bytes per row) or `escaped` (text with `\r` `\n` `\xNN` visible).
- **Colors**: regex highlight rules, the device's own ANSI colors kept, or no color at all.
- **Logs**: a text log identical to the screen (colors removed) and an optional raw byte log.
- **Settings menu** (`Ctrl-T m`): port, baud, autobaud list and markers, timestamp, hex, colors, CR/LF handling,
  log, DTR/RTS, profiles.
- **Reconnect**: unplug and plug the USB adapter, autocom waits and reopens it. Ports can be named by path,
  `/dev/serial/by-id/...`, `VID:PID`, or a word from the device name.
- Separate reader and writer threads, so typing never waits for incoming data.

- Port sharing: other programs use the same port at the same time, over TCP (all systems) or a virtual serial
  port (Linux, macOS), while autocom keeps showing everything. Your own typing always goes first.

- **Bookmarks**: mark lines and jump between them; a list of all marks.
- **Pause the view** (autoscroll off) without losing data; it is still logged and shown when resumed.
- **Split view**: text on the left, the same lines' bytes in hex on the right, scrolling together.
- **Search** the whole scrollback (200 000 lines by default) for text, whole words, regular expressions or hex
  bytes, with highlighted results, next/previous and a list of every match.
- **Filters**: show only, or hide, lines matching a pattern. Display only; logs keep everything.
- **Triggers**: when the device prints matching text, send a reply, run an autocom command or a program, or
  show a highlighted note with a beep.
- **Send files**: text line by line with optional pauses, or XMODEM (CRC, checksum, 1K blocks).
- **Replay** a raw log with its recorded timing, at any speed.
- **Session info**: USB details, modem lines (CTS, DSR, CD, RI), data rates, non-text byte count, quiet times,
  baud changes, reconnects.
- **Board reset** by pulsing DTR or RTS, scrollback saved to a file, a command prompt in raw mode.
- **Background sessions**: close the window and autocom keeps running (port open, data received and logged,
  triggers firing); `autocom -A` shows it again exactly as it was.
- **Panes**: several ports side by side in one terminal, used with the mouse or simple Alt keys.
- **Mouse and clipboard**: the wheel scrolls, dragging over text copies it.
- **Timing view**: each line's length in bytes and how long it took to arrive, and pauses inside lines.
- **Window title** shows the port and baud.
- **History file**: lines that leave the memory scrollback are kept on disk for the whole session.

Planned: a desktop window.

## Install

Linux (x86_64, arm64, armv7):

```sh
curl -fsSL https://raw.githubusercontent.com/itwasme-ulrich/autocom/main/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/itwasme-ulrich/autocom/main/install.ps1 | iex
```

Run the same command again to update. With Rust installed you can also build it yourself:
`cargo install --git https://github.com/itwasme-ulrich/autocom`.

To uninstall:

```sh
curl -fsSL https://raw.githubusercontent.com/itwasme-ulrich/autocom/main/install.sh | sh -s -- --uninstall
sh install.sh --uninstall           # from the source folder; --purge also removes your settings
```

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/itwasme-ulrich/autocom/main/install.ps1))) -Uninstall
```

Uninstalling ends running background sessions and removes the program. Settings and profiles are kept unless
you add `--purge` (`-Purge` on Windows).

On Linux, to open serial ports without sudo: `sudo usermod -aG dialout $USER`, then log out and back in.

## Use

```sh
autocom                                      # choose a port from the list (last one preselected)
                                             #   Tab: baud, 8N1/8E1/..., flow, autobaud, DTR, RTS first
autocom -y                                   # connect to the last used port without asking
autocom -L                                   # list ports (VID:PID, product, by-id path)
autocom /dev/ttyUSB0                         # this port, 115200, autobaud on
autocom COM5 -b 460800 --scan 115200,460800,230400 \
        -m 'Rebooting=115200' -m 'Starting application => 460800'
autocom 0403:6001 --tui -l                   # FTDI adapter, input line, log to autocom_<date>.log
autocom -p myboard                           # use the profile ~/.config/autocom/profiles/myboard.toml
```

### Keys

Prefix `Ctrl-T` (change with `--prefix ctrl-a`), then:

| Key | Action | Key | Action |
| --- | --- | --- | --- |
| `q` or `Ctrl-X` | quit | `m` | settings menu |
| `?` | help | `o` | choose another port |
| `i` | raw ↔ input line | `a` | autobaud on/off |
| `+` / `-` | next / previous baud | `t` | timestamp mode |
| `s` | silence lines on/off | `h` | hex: off / dump / escaped |
| `c` | colors: all / rules / device / off | `l` | log on/off |
| `e` | local echo | `n` | Enter sends CR / LF / CRLF |
| `d` / `r` | toggle DTR / RTS | `b` | send BREAK |
| `k` | clear screen | `S` or `I` | session info |
| `/` | search the scrollback | `:` | command prompt |
| `F` | filter lines | `w` | save the scrollback |
| `f` | send a text file | `X` | send with XMODEM |
| `R` | reset the board (DTR/RTS pulse) | `p` | pause / resume a replay |
| `v` | split view: text \| hex | `W` | wrap long lines on/off |
| `M` | bookmark a line | `[` / `]` | previous / next bookmark |
| `B` | list of bookmarks | `Space` | autoscroll on/off (pause the view) |
| `T` | timing view on/off | `D` | detach (background session) |
| `Ctrl-T` | send a literal Ctrl-T | | |

The help screen (`Ctrl-T ?`, or the first line of the menu) explains every command, the input-line commands and
common situations (garbage on screen, port busy, board reset, binary data), and lists your own shortcuts.

Input line: `Enter` sends the line, `↑`/`↓` history, `PgUp`/`PgDn` scroll, `Esc` back to the bottom.
Commands: `:baud 460800`, `:auto on|off`, `:ts relative`, `:hex dump`, `:log [file]`, `:silence 2.5`,
`:enter crlf`, `:send 01 02 ff`, `:break`, `:dtr off`, `:tcp 7777`, `:pty /tmp/ttyAUTOCOM`, `:find TEXT`,
`:filter REGEX`, `:hide REGEX`, `:trigger ...`, `:sendfile FILE`, `:xmodem FILE`, `:delay 2 20`, `:write [FILE]`,
`:reset`, `:info`, `:save`, `:raw`, `:q`. Start a line with `::` to send a `:`. In raw mode the same commands are
typed after `Ctrl-T :`.

## Search

`Ctrl-T /` (or `Ctrl-F` in input-line mode) opens the search bar. It searches every line still in memory, as shown,
and keeps up while new lines arrive.

| Key | Action |
| --- | --- |
| typing | search as you type; the newest match is selected |
| `Enter` / `↓` | next match (newer) |
| `↑` / `Shift-Enter` | previous match (older) |
| `Alt-C` / `Alt-W` / `Alt-R` | match case / whole word / regular expression |
| `Alt-X` | hex bytes: `4f 4b` finds `OK`, non-text bytes as shown (`\x01`), and rows of the hex dump |
| `Alt-L` | list every match; `Enter` jumps to it |
| `PgUp` / `PgDn` | scroll |
| `Esc` | close the bar and stay at the match |

The number of lines kept is `display.scrollback` (200 000 by default). For older data, search the log file.

## Bookmarks

`Ctrl-T M` marks a line: the newest one, the line at the bottom of a scrolled-back view, or the selected match
while searching (`Alt-M` in the search bar). Marked lines show a diamond and a tinted background.
`Ctrl-T [` and `Ctrl-T ]` jump to the previous / next mark and keep the full-screen view open:

| Key | Action |
| --- | --- |
| `↑` `↓` `PgUp` `PgDn` | move the highlighted line |
| `[` `]` (or `p` `n`) | previous / next mark |
| `m` | mark / unmark the highlighted line |
| `l` | list of marks |
| `Esc` | back |

`Ctrl-T B` lists all marks (`Enter` goes to one, `d` deletes, `D` deletes all). Commands: `:mark [label]`,
`:mark next`, `:mark prev`, `:mark list`, `:mark clear`. Marks last while their lines are kept.

## Background sessions

Start autocom with `-S` and it runs in the background, shown in this terminal:

```
autocom -S /dev/ttyUSB0 -b 115200
```

Close the terminal tab (or press `Ctrl-T D`) and autocom keeps going: the port stays open, data is received,
logged and checked by triggers. Later, in any terminal:

```
autocom -A                 # show it again (the only session, or a list to pick from)
autocom -A ttyUSB0         # by name
autocom --sessions         # list running sessions
autocom --kill ttyUSB0     # end one
```

It comes back exactly as it was: the same screen and scrollback, input-line mode, open menus, bookmarks and
settings. The name comes from the port (`ttyUSB0`), or give one with `-S=NAME`. Running `autocom -S` again
with the same port shows the running session instead of starting a second one. To always run like this, set
`background = true` under `[session]` in the settings file.

Sessions run on this computer only: a window connects to its session over 127.0.0.1 with a random key stored
in a file only you can read (in the autocom state folder).

## Panes

Give several ports, or `--panes`, to see them side by side:

```
autocom /dev/ttyUSB0 /dev/ttyUSB1 -b 115200
autocom --panes            # one pane that asks for its port; add more with Alt+\
```

Each pane is a complete autocom with its own port, settings, log and menu (`Ctrl-T m` inside the pane).

Already working in a normal window? `Ctrl-T |` opens a second pane on the right and `Ctrl-T "` one below
(also in the menu under Actions, or the command `:pane` / `:pane down`). The window you were in goes on in the
first pane with its port, settings, log and screen, and the new pane asks for its port. Inside panes the same
keys split the pane you are in.

| Mouse | |
| --- | --- |
| click a pane | type into it |
| drag a border | resize panes |
| top bar buttons | split right, split down, close, zoom, detach, help |
| wheel | scroll back |
| drag over text | select and copy |

| Key | Action |
| --- | --- |
| `Alt+←` `↑` `↓` `→` | go to the pane on that side |
| `Alt+1` .. `Alt+9` | go to pane 1 .. 9 |
| `Alt+\` / `Alt+-` | split right / split down (the new pane asks for its port) |
| `Alt+Shift+arrows` | move the border |
| `Alt+z` | zoom the pane, again to go back |
| `Alt+x` | close the pane |
| `Alt+q` | close all and quit |
| `Alt+?` | help |

`autocom -S --panes PORT1 PORT2` runs the whole set as one background session.

## Mouse, clipboard and window title

In the full-screen view (input-line mode, menus, split view, search) the mouse wheel scrolls and dragging over
text selects it and copies it to the clipboard. Hold Shift to use the terminal's own selection instead;
menu > Input > Mouse turns it off. In raw mode the terminal's own selection and scrolling work as usual.

Copying uses `wl-copy`, `xclip` or `xsel` when installed (the text then stays on the clipboard after autocom
ends), otherwise the system clipboard directly, and also sends it to the terminal (OSC 52, which works over SSH
in terminals that support it).

The window or tab title shows the port and baud, e.g. `ttyUSB0 460800`, and is put back when autocom ends
(menu > Display > Window title).

## Timing view

`Ctrl-T T` (or menu > Display > Timing) adds to each line its length on the wire and the time from its first
to its last byte, and shows pauses inside a line where they happen:

```
[10:21:09.470] AT+CSQ<+3.20 ms>  <8 B, 3.21 ms>
[10:21:09.502] +CSQ: 23,99  <13 B>
```

Pauses from 2 ms are shown (menu > Timing: show pauses from). Times are when the computer received the data:
USB serial adapters deliver it in packets (FTDI every 16 ms by default), so smaller gaps are not visible.

## History file

The scrollback keeps 200 000 lines in memory (`display.scrollback`). Older lines go to a history file, so
scrolling, search, bookmarks and `Ctrl-T w` reach back to the start of the session. The file is private and is
removed when autocom ends (`display.disk_history = false`, or menu > Display, turns it off). For a permanent
record use the log (`Ctrl-T l`).

## Pausing the view

`Ctrl-T Space` (or menu Display, or `:autoscroll off`) stops the view from following new data. Data is still
received, logged, shared and checked by triggers; when autoscroll is turned back on, the lines that arrived are
shown. In the full-screen view the content stays still while you read it.

## Split view

`Ctrl-T v` (or `:split`, or menu Display) shows each line on the left and its received bytes in hex on the right,
on the same rows, so both sides always scroll together. CR and LF bytes are included, so line endings, stray
control bytes and binary data in a text protocol are easy to spot. The hex side uses 16 bytes per row on wide
terminals (8 on narrow ones) and colors bytes by kind: text, CR/LF, control bytes, ESC, bytes from 0x80.

Search, filters and replay work in split view. In raw mode keys still go to the device; `Shift+PgUp` /
`Shift+PgDn` / `Shift+Up` / `Shift+Down` scroll. In input-line mode `PgUp` / `PgDn` scroll. `display.split = true`
starts in split view.

## Filters

`:filter error|warn` shows only matching lines, `:hide heartbeat` drops matching lines, `:filter off` shows all.
Lowercase patterns ignore case. autocom's own notes are always shown. Filters change only the display: the log,
triggers and shared ports still get every byte. Also in the menu (Display) and as `display.show_only` /
`display.hide` in a profile.

## Triggers

A trigger watches the received text (colors removed, one line at a time, including a line still coming in, so a
prompt without a newline works) and runs an action:

```text
:trigger add Hit any key => \r              send Enter when U-Boot asks
:trigger add login: => root\r                answer a login prompt
:trigger add Kernel panic => note: PANIC     highlighted note and a beep
:trigger add ^Ready => :log on               run an autocom command
:trigger add DONE => !./next-step.sh         run a program
:trigger list | on | off | del N | reset | clear
```

`:save` writes them to the profile. In a settings file:

```toml
[[triggers]]
pattern = "Hit any key to stop autoboot"
send = "\r"
once = true          # only the first time (until :trigger reset)

[[triggers]]
pattern = '(?i)assert|panic'
note = "crash"
bell = true
cooldown = 5.0       # seconds before it may fire again (default 0.5)
```

Fields: `pattern`, one of `send` / `command` / `shell`, `note`, `bell`, `once`, `cooldown`, `delay_ms`, `enabled`.
Each trigger fires at most once per line.

## Sending files

- `Ctrl-T f` or `:sendfile FILE`: a text file, line by line, each line ending with what Enter sends. Boards with a
  small input buffer: `:delay 2 20` pauses 2 ms per character and 20 ms per line (menu Input, or
  `input.char_delay_ms` / `input.line_delay_ms`); pasting uses the same pauses.
- `Ctrl-T X` or `:xmodem FILE`: XMODEM. Start the receiver on the board first (for example `loadx`), then send.
  CRC or checksum is chosen by the receiver; `:xmodem1k FILE` uses 1K blocks. While it runs, the device's answers go
  to the transfer instead of the screen. The same key cancels.

`Tab` completes file names in the command prompt.

## Replay

Record with raw bytes (`--log-raw`, or menu Log): next to `name.log.raw` autocom writes `name.log.raw.time` with
the arrival time of each chunk. Then:

```sh
autocom --replay name.log.raw              # recorded timing
autocom --replay name.log.raw --speed 4    # four times faster; Ctrl-T p pauses, :speed 0.5 slows down
autocom --replay name.log.raw --speed 0 -t off | grep -c ERROR    # as fast as possible, into a pipe
```

Search, filters, the hex view, triggers and logging work on a replay as on a live port. Without the timing file,
bytes are paced by the baud rate (`-b`).

## Session info

`Ctrl-T S` shows, live: the device and its USB details (VID:PID, maker, product, serial number, stable path),
line settings, DTR/RTS and the CTS/DSR/CD/RI inputs, time connected and reconnects; bytes and lines in and out,
current and peak rates, line load, the count of non-text bytes (a high count means a wrong baud rate or binary
data), time since the last data and the longest quiet time; autobaud state and baud changes; log, profile,
triggers, filters, sharing, transfers. `r` resets the peaks.

`Ctrl-T R` resets the board by turning DTR off for 100 ms (`input.reset_line` = `dtr`, `rts` or `both`,
`input.reset_ms`). `Ctrl-T w` or `:write FILE` saves the scrollback as plain text.

## Sharing the port

autocom keeps the port open and lets other programs in: a flashing tool, a test script, a second terminal.
They receive everything the device sends; what they send goes to the device, behind your own typing.

```sh
autocom /dev/ttyUSB0 --tcp 7777           # TCP on this computer: nc 127.0.0.1 7777
autocom /dev/ttyUSB0 --tcp :7777          # also reachable from other computers
autocom /dev/ttyUSB0 --pty                # virtual serial port /tmp/ttyAUTOCOM (Linux, macOS)
autocom /dev/ttyUSB0 --pty /tmp/ttyBOARD --share-read-only
```

A program opens `/tmp/ttyAUTOCOM` exactly like a serial port; its baud setting does not matter, autocom
talks to the device. Data sent by other programs is shown like local echo. Both can be switched on and off live
in the menu (section Share) or with `:tcp` / `:pty`, and kept in a profile:

```toml
[share]
tcp = "7777"                 # "" = off, "7777" = this computer, ":7777" = all networks, "addr:port"
pty = "/tmp/ttyAUTOCOM"      # "" = off
allow_write = true           # false: other programs only receive
show_tx = true               # show what they send
```

On Windows use TCP; a TCP-to-COM bridge such as a virtual COM port driver can turn it into a COM port if a tool
needs one.

## Port in use

When another program has the port open, autocom says which one (program, pid, user, command line) and shows
it in a list: `k` ends it (`K` at once), and autocom connects as soon as the port is free. The port chooser marks
ports in use, and `:who` (menu Actions) or `autocom --who PORT` shows them any time.

On Linux every program of your own is found; other users' programs are visible with `sudo`. On macOS `lsof` is
used. Windows does not say which program has a COM port, so only autocom background sessions are named there.

### Sniffing

`s` in that list (or in the port chooser), `:sniff`, or `autocom --sniff PORT` watches the traffic of a USB serial
adapter while the other program keeps it: what the device sends is shown as usual, what the program sends to the
device as yellow `»` lines, and the baud it sets is noted. Nothing is sent; `:sniff off` opens the port normally.
Search, filters, triggers, hex, timing and logging work as on a normal connection.

It uses the kernel's USB monitor, so it works on Linux with USB adapters (FTDI, CP210x, CH340, PL2303, CDC ACM
boards) and needs:

```sh
sudo modprobe usbmon                       # once per boot
sudo autocom --sniff /dev/ttyUSB0          # or give yourself read access until the next reboot:
sudo setfacl -m u:$USER:r /dev/usbmon1     #   the number is the adapter's USB bus (autocom tells you which)
```

For an on-board UART, or on Windows, let autocom open the port and give the other program the virtual port
(`--pty`) or TCP (`--tcp`) instead: see Sharing the port.

## Settings and profiles

On first run autocom writes its default settings file and uses it from then on:

| | Linux | Windows |
| --- | --- | --- |
| Default settings | `~/.config/autocom/config.toml` | `%APPDATA%\autocom\config.toml` |
| Profiles | `~/.config/autocom/profiles/<name>.toml` | `%APPDATA%\autocom\profiles\<name>.toml` |

If a file named `autocom.toml` exists in the folder where you start autocom, it is used instead of the default
file. That keeps settings next to a project, or on a USB stick.

In the menu (`Ctrl-T m`, section Profile):

- **Active profile**: Enter opens the list of profiles and switches to the one you pick, live.
- **Save to active profile** (or `s` anywhere in the menu): writes the current settings.
- **Save as**: type a name (`myboard`) or a path (`./autocom.toml`); the new file becomes the active profile.
- **Ask for port at start**: turn off to connect straight to the saved port.

Every key in a settings file is optional. `autocom --print-config` shows all of them,
`--save-profile NAME` writes the current command-line options as a profile. See
[examples/two-speed.toml](examples/two-speed.toml).

### Colors

The `[theme]` section sets the colors of autocom's own text. A color is one or more of `bold`, `dim`,
`italic`, `underline`, a name (`red`, `green`, `yellow`, `blue`, `magenta`, `cyan`, `white`, `gray`, with
`bright-` in front for the light variant) or `#rrggbb`.

```toml
[theme]
banner = "bold bright-green"      # name and version at start
notice = "bright-cyan"            # status messages
error = "bold bright-red"
autobaud = "bold bright-yellow"   # [AUTOBAUD: N] lines
timestamp = "bright-blue"
silence = "bright-magenta"        # silence lines
sent = "yellow"                   # sniffing: what the other program sends
accent = "bright-cyan"            # menu and help frames
```

### Shortcuts

Each `[[keys]]` entry binds a key to one action: `send` (text to the device, with `\r \n \t \e \xNN`),
`command` (an input-line command such as `:baud 230400`) or `shell` (a command run on your computer, its output
shown in the terminal). Keys: `F1`…`F12`, `alt-x`, `ctrl-x`, `shift-F2`, or `prefix x` for `Ctrl-T` then `x`.
`note` is shown in the help screen.

```toml
[[keys]]
key = "F5"
send = "reboot\r"
note = "restart the board"

[[keys]]
key = "alt-b"
command = ":baud 230400"

[[keys]]
key = "prefix 9"
shell = "./flash.sh build/app.bin"
note = "flash the application"
```

## How autobaud works

1. **Markers** (optional): a regex per baud. When the text matches, autocom switches at once.
2. **Text check**: windows of 48 bytes are scored by the share of valid text (printable ASCII, CR/LF/TAB/ESC,
   valid UTF-8). Two garbage windows in a row start a scan.
3. **Scan order**: the baud the garbage pattern points to (reading too fast gives runs like `x`, `<`, `0xF8`), bauds
   that worked before on this port, the profile's `scan` list, then a wide list (9600 … 3 000 000). Each candidate is
   judged on about 24 bytes or 120 ms. If nothing gives clean text, autocom keeps the best one and waits 3 s.

Bytes read at the wrong speed cannot be decoded afterwards, so markers are the way to lose nothing. A silent device
cannot be detected; autocom waits for data.

## Build from source

Needs Rust (https://rustup.rs) and a C linker. No other system libraries (no libudev).

```sh
sudo apt install build-essential        # Fedora: sudo dnf install gcc, Arch: sudo pacman -S base-devel
cargo build --release                    # binary: target/release/autocom
cargo test
```

Or, inside the source folder, `sh install.sh` does all of it: installs the system packages listed in
[packages.txt](packages.txt) (apt, dnf, pacman, apk, zypper) and Rust if missing, builds, and copies `autocom` to
`~/.local/bin`. `AUTOCOM_WITH_TEST_TOOLS=1 sh install.sh` also installs `socat` and `python3`.

To try autocom without a board, link two virtual ports and type into one of them:

```sh
socat pty,raw,echo=0,link=/tmp/ttyV0 pty,raw,echo=0,link=/tmp/ttyV1 &
autocom /tmp/ttyV0                       # in another terminal: cat /tmp/ttyV1, or echo hello > /tmp/ttyV1
```

Release binaries are built by GitHub Actions when a `v*` tag is pushed.
