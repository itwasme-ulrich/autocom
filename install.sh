#!/bin/sh
# autocom installer for Linux (x86_64, aarch64, armv7).
#   curl -fsSL https://raw.githubusercontent.com/itwasme-ulrich/autocom/main/install.sh | sh
# Options (environment):
#   AUTOCOM_VERSION=v0.1.0   install this tag instead of the latest release
#   AUTOCOM_DIR=/usr/local/bin   install folder (default ~/.local/bin)
#   AUTOCOM_FROM_SOURCE=1    build from source instead of downloading a release
#   AUTOCOM_WITH_TEST_TOOLS=1  also install socat and python3 (testing without a board)
# Building from source installs the system packages listed in packages.txt.
# Run inside the source folder (sh install.sh) it builds that source.
# Running it again updates autocom.
# Uninstall:
#   sh install.sh --uninstall            remove autocom, keep your settings and profiles
#   sh install.sh --uninstall --purge    also remove settings, profiles and remembered state
#   curl -fsSL .../install.sh | sh -s -- --uninstall
set -eu

UNINSTALL=0
PURGE=0
for a in "$@"; do
  case "$a" in
    --uninstall|uninstall) UNINSTALL=1 ;;
    --purge) PURGE=1 ;;
    -h|--help) sed -n '2,17p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) printf '%s\n' "autocom-install: unknown option $a (use --uninstall, --purge)" >&2; exit 2 ;;
  esac
done
[ "${AUTOCOM_UNINSTALL:-0}" = 1 ] && UNINSTALL=1

REPO="${AUTOCOM_REPO:-itwasme-ulrich/autocom}"
DIR="${AUTOCOM_DIR:-$HOME/.local/bin}"
VERSION="${AUTOCOM_VERSION:-latest}"

say() { printf '%s\n' "autocom-install: $*"; }
die() { say "error: $*" >&2; exit 1; }

install_bin() {
  mkdir -p "$DIR"
  if [ -w "$DIR" ]; then
    install -m 755 "$1" "$DIR/autocom"
  else
    say "$DIR is not writable, using sudo"
    sudo install -m 755 "$1" "$DIR/autocom"
  fi
  say "installed $DIR/autocom ($("$DIR/autocom" --version 2>/dev/null || echo '?'))"
}

finish() {
  case ":$PATH:" in
    *":$DIR:"*) ;;
    *) say "add $DIR to PATH, e.g.: echo 'export PATH=\"$DIR:\$PATH\"' >> ~/.bashrc && . ~/.bashrc" ;;
  esac
  # Serial ports on most distros belong to the dialout (Debian/Ubuntu) or uucp (Arch) group.
  for g in dialout uucp; do
    if getent group "$g" >/dev/null 2>&1; then
      if [ "$(id -u)" != 0 ] && ! id -nG 2>/dev/null | tr ' ' '\n' | grep -qx "$g"; then
        say "to open serial ports without sudo: sudo usermod -aG $g \$USER   (then log out and back in)"
      fi
      break
    fi
  done
  say "done. Try: autocom -L   then   autocom"
  exit 0
}

uninstall() {
  found=""
  # The install folder, the usual places, and whatever "autocom" is on the PATH.
  for f in "$DIR/autocom" "$HOME/.local/bin/autocom" /usr/local/bin/autocom "$HOME/.cargo/bin/autocom" "$(command -v autocom 2>/dev/null || true)"; do
    [ -n "$f" ] && [ -f "$f" ] || continue
    case " $found " in *" $f "*) continue ;; esac
    found="$found $f"
  done
  if [ -z "$found" ]; then
    say "autocom is not installed (nothing found in $DIR, ~/.local/bin, /usr/local/bin, ~/.cargo/bin)"
  else
    # End background sessions first, so no autocom keeps a port open.
    for f in $found; do
      for s in $("$f" --sessions 2>/dev/null | awk '$1 != "no" {print $1}'); do
        "$f" --kill "$s" >/dev/null 2>&1 && say "ended background session $s"
      done
      break
    done
    for f in $found; do
      if [ -w "$(dirname "$f")" ]; then rm -f "$f"; else sudo rm -f "$f"; fi
      say "removed $f"
    done
  fi
  cfg="${XDG_CONFIG_HOME:-$HOME/.config}/autocom"
  state="${XDG_STATE_HOME:-$HOME/.local/state}/autocom"
  if [ "$PURGE" = 1 ]; then
    rm -rf "$cfg" "$state"
    say "removed settings and profiles ($cfg) and state ($state)"
  else
    [ -d "$cfg" ] && say "kept your settings and profiles in $cfg (add --purge to remove them too)"
    [ -d "$state" ] && rm -rf "$state/sessions"
  fi
  say "done"
  exit 0
}

[ "$UNINSTALL" = 1 ] && uninstall

# Install the system packages listed in packages.txt (next to this script) for this distro.
install_packages() {
  PM=""
  for m in apt-get dnf pacman apk zypper; do
    if command -v "$m" >/dev/null 2>&1; then PM="$m"; break; fi
  done
  [ -n "$PM" ] || { say "unknown package manager; make sure gcc and curl are installed"; return 0; }
  key="$PM"; [ "$PM" = apt-get ] && key=apt
  list=""
  if [ -f packages.txt ]; then
    list="$(sed -n "s/^$key:[[:space:]]*//p" packages.txt)"
    if [ "${AUTOCOM_WITH_TEST_TOOLS:-0}" = 1 ]; then
      list="$list $(sed -n "s/^$key-optional:[[:space:]]*//p" packages.txt)"
    fi
  fi
  if [ -z "$list" ]; then
    case "$key" in
      apt) list="build-essential curl ca-certificates" ;;
      dnf|zypper) list="gcc curl" ;;
      pacman) list="base-devel curl" ;;
      apk) list="build-base curl" ;;
    esac
  fi
  # Skip if everything is there already (apt: ask dpkg; others: check for cc and curl).
  missing=""
  if [ "$key" = apt ]; then
    for p in $list; do dpkg -s "$p" >/dev/null 2>&1 || missing="$missing $p"; done
  elif ! command -v cc >/dev/null 2>&1 || ! command -v curl >/dev/null 2>&1 || [ "${AUTOCOM_WITH_TEST_TOOLS:-0}" = 1 ]; then
    missing="$list"
  fi
  [ -n "$missing" ] || return 0
  SUDO=""
  [ "$(id -u)" = 0 ] || SUDO="sudo"
  say "installing packages:$missing"
  case "$PM" in
    apt-get) $SUDO apt-get update -qq && $SUDO apt-get install -y -qq $missing >/dev/null ;;
    dnf) $SUDO dnf install -y -q $missing ;;
    pacman) $SUDO pacman -S --noconfirm --needed $missing ;;
    apk) $SUDO apk add $missing ;;
    zypper) $SUDO zypper install -y $missing ;;
  esac || die "package install failed: $missing"
}

ensure_cargo() {
  install_packages
  if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
    PATH="$HOME/.cargo/bin:$PATH"
  fi
  if ! command -v cargo >/dev/null 2>&1; then
    say "Rust is not installed; installing it with rustup (minimal profile, into ~/.cargo)"
    command -v curl >/dev/null 2>&1 || die "need curl to install Rust"
    curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null || die "rustup install failed"
    PATH="$HOME/.cargo/bin:$PATH"
  fi
  command -v cc >/dev/null 2>&1 || die "no C linker (cc); install gcc (e.g. sudo apt install build-essential) and run again"
}

# Source folder: build what is here.
if [ "${AUTOCOM_FROM_SOURCE:-0}" = 1 ] || { [ -f Cargo.toml ] && grep -q '^name = "autocom"' Cargo.toml; }; then
  if [ -f Cargo.toml ] && grep -q '^name = "autocom"' Cargo.toml; then
    ensure_cargo
    say "building from source in $(pwd) (first build takes a minute or two)"
    cargo build --release --locked || cargo build --release || die "build failed"
    install_bin target/release/autocom
    finish
  fi
fi

case "$(uname -s)" in
  Linux) ;;
  *) die "this script is for Linux; on Windows use install.ps1" ;;
esac

case "$REPO" in
  OWNER/*) die "no download location set yet. Either run this script inside the source folder (it builds from source), or set AUTOCOM_REPO=<github-user>/autocom" ;;
esac
case "$(uname -m)" in
  x86_64|amd64) TARGET=x86_64-unknown-linux-musl ;;
  aarch64|arm64) TARGET=aarch64-unknown-linux-musl ;;
  armv7l|armv7*) TARGET=armv7-unknown-linux-musleabihf ;;
  *) die "no prebuilt binary for $(uname -m); try: cargo install --git https://github.com/$REPO" ;;
esac

if command -v curl >/dev/null 2>&1; then
  fetch() { curl -fsSL "$1" -o "$2"; }
elif command -v wget >/dev/null 2>&1; then
  fetch() { wget -q "$1" -O "$2"; }
else
  die "need curl or wget"
fi

ASSET="autocom-$TARGET.tar.gz"
if [ "$VERSION" = latest ]; then
  BASE="https://github.com/$REPO/releases/latest/download"
else
  BASE="https://github.com/$REPO/releases/download/$VERSION"
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT INT TERM
say "downloading $ASSET ($VERSION)"
if ! fetch "$BASE/$ASSET" "$TMP/$ASSET"; then
  say "download failed: $BASE/$ASSET"
  if [ "${AUTOCOM_NO_BUILD:-0}" != 1 ]; then
    say "falling back to building from source"
    ensure_cargo
    cargo install --locked --git "https://github.com/$REPO" --root "$TMP/root" || die "build from source failed"
    install_bin "$TMP/root/bin/autocom"
    finish
  fi
  die "no release found"
fi
if fetch "$BASE/$ASSET.sha256" "$TMP/$ASSET.sha256" 2>/dev/null; then
  want="$(cut -d' ' -f1 < "$TMP/$ASSET.sha256")"
  if command -v sha256sum >/dev/null 2>&1; then
    got="$(sha256sum "$TMP/$ASSET" | cut -d' ' -f1)"
  else
    got="$(shasum -a 256 "$TMP/$ASSET" | cut -d' ' -f1)"
  fi
  [ "$want" = "$got" ] || die "checksum mismatch (want $want, got $got)"
  say "checksum ok"
else
  say "warning: no checksum file, skipping verification"
fi

tar -xzf "$TMP/$ASSET" -C "$TMP"
install_bin "$TMP/autocom"
finish
