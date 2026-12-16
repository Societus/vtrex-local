#!/bin/sh
# install.sh — vtrex one-line installer (card C9, step 2; spec §9).
#
# Shapes (all supported):
#   1. one-line, piped:   curl -fsSL https://<host>/install.sh | sh
#                         (with an artifact source, e.g.
#                          curl -fsSL https://<host>/install.sh \
#                            | VTREX_DEB_URL=https://<host>/vtrex.deb sh)
#   2. local file:        sh install.sh --deb /path/vtrex_1.2.0_amd64.deb
#                         sh install.sh --bin /path/to/vtrex
#   3. env download:      VTREX_DEB_URL=https://<host>/vtrex.deb sh install.sh
#
# POSIX sh only (dash / busybox ash / bash) — nothing here needs bash, so
# the curl|sh shape works anywhere sh does.
#
# Idempotent (card step 2): re-runs converge to the same end state —
# same-version .deb reinstall, binary+unit overwrite, daemon-reload,
# enable, restart. Nothing is deleted; no prompt can hang an automated
# run (the detect-then-ask block below never prompts without a tty, and
# DEBIAN_FRONTEND=noninteractive forces the tui default).
#
# The unit embedded below MUST stay byte-identical to
# packaging/vtrex.service — the CI drift-checks the two between the
# BEGIN/END markers.
#
# No release host is wired yet (the repo is code-only; nothing is pushed
# by this chain). Until one exists, give --deb/--bin/VTREX_DEB_URL
# explicitly — this script never invents a download URL.
set -u

die() { echo "install.sh: $*" >&2; exit 1; }
log() { echo "install.sh: $*"; }

usage() {
    cat <<'USAGE'
usage: install.sh [--deb FILE | --bin FILE]

  --deb FILE     install a local vtrex .deb (dpkg -i). The package's
                 postinst does the detect-then-ask, records the
                 management surface, enables and starts vtrex.service.
  --bin FILE     install a bare binary — for systems without dpkg
                 (Arch etc.): copies /usr/bin/vtrex, writes the systemd
                 unit, records the management surface, enables/starts.
  VTREX_DEB_URL  download the .deb from this URL, then dpkg -i it.

One-line shape:  curl -fsSL <url>/install.sh | sh
USAGE
}

# The surface hint card step 2 and spec §3 step 1 require: docs URL +
# `vtrex tui` + MCP URL. Defaults shown; if the operator changed
# mcp.bind/port in config.toml, the URLs move with it.
print_hints() {
    cat <<'HINTS'

vtrex is installed. The line that matters (spec §3):

  Docs:  http://127.0.0.1:8420/docs
  TUI:   vtrex tui
  MCP:   http://127.0.0.1:8420/mcp

Management surface was recorded at install (detect-then-ask); change it
later with: vtrex config set management gui|tui
HINTS
}

# --- arguments ----------------------------------------------------------------
DEB_FILE=""
BIN_FILE=""
while [ $# -gt 0 ]; do
    case "$1" in
        --deb)
            shift
            [ $# -gt 0 ] || die "--deb needs a file argument"
            DEB_FILE="$1"
            ;;
        --bin)
            shift
            [ $# -gt 0 ] || die "--bin needs a file argument"
            BIN_FILE="$1"
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            die "unknown argument: $1 (see --help)"
            ;;
    esac
    shift
done

# --- source sanity -------------------------------------------------------------
if [ -n "$BIN_FILE" ] && { [ -n "$DEB_FILE" ] || [ -n "${VTREX_DEB_URL:-}" ]; }; then
    die "pick ONE source: --deb FILE, --bin FILE, or VTREX_DEB_URL"
fi
if [ -z "$BIN_FILE" ] && [ -z "$DEB_FILE" ] && [ -z "${VTREX_DEB_URL:-}" ]; then
    usage
    die "no artifact source — pass --deb FILE, --bin FILE, or set VTREX_DEB_URL"
fi

# --- root check (writes /usr/bin + /lib/systemd/system) ------------------------
[ "$(id -u)" = 0 ] || die "needs root — re-run with sudo"

# --- path A: a .deb (dpkg -i; postinst does detect-then-ask + enable) ----------
if [ -z "$BIN_FILE" ]; then
    command -v dpkg >/dev/null 2>&1 ||
        die "dpkg not found — on non-Debian systems use --bin FILE"
    if [ -n "$DEB_FILE" ]; then
        [ -f "$DEB_FILE" ] || die "--deb file not found: $DEB_FILE"
        SRC_DEB="$DEB_FILE"
    else
        # VTREX_DEB_URL: download to a temp dir, clean up on exit.
        if command -v curl >/dev/null 2>&1; then
            HAVE_CURL=1
        else
            HAVE_CURL=0
        fi
        if command -v wget >/dev/null 2>&1; then
            HAVE_WGET=1
        else
            HAVE_WGET=0
        fi
        if [ "$HAVE_CURL" = 0 ] && [ "$HAVE_WGET" = 0 ]; then
            die "VTREX_DEB_URL is set but neither curl nor wget is available"
        fi
        TMPD="$(mktemp -d)" || die "mktemp failed"
        trap 'rm -rf "$TMPD"' EXIT
        SRC_DEB="$TMPD/vtrex.deb"
        if [ "$HAVE_CURL" = 1 ]; then
            curl -fsSL "$VTREX_DEB_URL" -o "$SRC_DEB" ||
                die "download failed: $VTREX_DEB_URL"
        else
            wget -qO "$SRC_DEB" "$VTREX_DEB_URL" ||
                die "download failed: $VTREX_DEB_URL"
        fi
        log "downloaded $VTREX_DEB_URL"
    fi
    dpkg -i "$SRC_DEB" || die "dpkg -i failed"
    print_hints
    exit 0
fi

# --- path B: a bare binary (no dpkg; Arch etc.) --------------------------------
[ -f "$BIN_FILE" ] || die "--bin file not found: $BIN_FILE"

log "installing /usr/bin/vtrex from $BIN_FILE"
# Copy-then-rename: a running daemon holds the old binary open; renaming
# over it never hits ETXTBSY mid-write.
cp "$BIN_FILE" /usr/bin/.vtrex.new || die "copy to /usr/bin failed"
chmod 0755 /usr/bin/.vtrex.new || die "chmod failed"
mv -f /usr/bin/.vtrex.new /usr/bin/vtrex || die "rename into /usr/bin failed"
[ -x /usr/bin/vtrex ] || die "installed binary is not executable"

log "installing /lib/systemd/system/vtrex.service"
mkdir -p /lib/systemd/system || die "cannot create /lib/systemd/system"
# --- BEGIN EMBEDDED UNIT (drift-checked against packaging/vtrex.service) ---
cat <<'VTREX_UNIT_EOF' > /lib/systemd/system/vtrex.service
# vtrex.service — Field Manual Vault daemon unit (card C9, steps 1+3;
# spec §9; remote-bind card step 6 adds the user-choice and manual-enable
# notes). Shipped by the .deb at /usr/lib/systemd/system/vtrex.service and
# embedded verbatim in packaging/install.sh (the CI drift-checks the two).
#
# Headless first-class (spec §2/§9, card step 3): this unit never needs a
# display. Install-time detection picks the management SURFACE only
# (config.toml `management`); the daemon's mode never changes.
[Unit]
Description=Field Manual Vault: local corpus daemon (MCP + control API + docs)
After=network.target

[Service]
ExecStart=/usr/bin/vtrex serve
Restart=on-failure
RestartSec=3
# User choice (remote-bind card step 6): the installing user is the
# default choice — the daemon's data and config live in that user's
# ~/.local/share/fmv (spec §10), and root is more privilege than the
# daemon needs. A system unit with no User= line runs as root, which is
# what the shipped .deb flow assumes (postinst records config with
# HOME=/root). To run as the installing user instead, set User= to their
# name and point HOME at their home; both lines must change together.
#User=installing-user
#Environment=HOME=/home/installing-user
# systemd does not set $HOME for system services; the daemon resolves its
# data dir (~/.local/share/fmv, spec §10) from HOME. Pin it so the service
# reads the same config.toml the installer records the management surface
# into (the .deb postinst and install.sh --bin both run as root and both
# pin HOME=/root when recording).
Environment=HOME=/root
# Manual enabling (remote-bind card step 6): nothing auto-enables the
# unit. On the daemon machine, once, as root:
#   systemctl enable --now vtrex
# (--now starts the daemon immediately; every later boot starts it via
# multi-user.target. Check on it with: systemctl status vtrex)

[Install]
WantedBy=multi-user.target
VTREX_UNIT_EOF
# --- END EMBEDDED UNIT ------------------------------------------------------
chmod 0644 /lib/systemd/system/vtrex.service || die "chmod unit failed"

# --- detect-then-ask: same contract as the .deb postinst (kept side by
# side on purpose — the --bin path has no postinst; both are E2E-proven) ---
if [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${DISPLAY:-}" ]; then
    DISPLAY_FOUND=1
else
    DISPLAY_FOUND=0
fi
PROMPTABLE=0
case "${DEBIAN_FRONTEND:-}" in
    noninteractive) PROMPTABLE=0 ;;
    *)
        if [ "$DISPLAY_FOUND" = 1 ] && [ -t 0 ] && [ -e /dev/tty ]; then
            PROMPTABLE=1
        fi
        ;;
esac
SURFACE=tui
if [ "$PROMPTABLE" = 1 ]; then
    printf 'GUI or TUI management? [gui/tui] (default: gui): ' >/dev/tty
    ANSWER=""
    # -t bounds the wait so even a tty nobody answers cannot hang; the
    # timeout/invalid fallback is the display's recommended surface.
    if read -r -t 120 ANSWER </dev/tty; then
        case "$ANSWER" in
            t* | T*) SURFACE=tui ;;
            *) SURFACE=gui ;;
        esac
        log "management surface chosen at the prompt: $SURFACE"
    else
        SURFACE=gui
        log "no answer at the prompt (timeout or closed tty) — defaulting management=gui"
    fi
elif [ "${DEBIAN_FRONTEND:-}" = noninteractive ]; then
    SURFACE=tui
    log "DEBIAN_FRONTEND=noninteractive — defaulting management=tui, no prompt"
elif [ "$DISPLAY_FOUND" = 1 ]; then
    SURFACE=tui
    log "display present but no tty — defaulting management=tui, no prompt"
else
    SURFACE=tui
    log "headless environment (no DISPLAY/WAYLAND_DISPLAY) — management=tui; a GUI would have nothing to draw on, so the ask is skipped (spec §9)"
fi

# --- record the choice via the installed binary (no schema duplication) ----
# HOME is pinned explicitly: dpkg/sudo environments vary, and the unit
# runs the daemon with HOME=/root — the record must land in the same
# config.toml the service reads.
HOME=/root
export HOME
if /usr/bin/vtrex config set management "$SURFACE"; then
    log "recorded management=$SURFACE (config.toml)"
else
    log "WARNING: could not record management=$SURFACE — set it later with: vtrex config set management $SURFACE"
fi

# --- enable + start (tolerant: a service that will not start is reported) --
if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
    if systemctl daemon-reload && systemctl enable vtrex.service; then
        log "vtrex.service enabled (systemd)"
    else
        log "WARNING: systemctl enable failed — run: systemctl enable --now vtrex.service"
    fi
    if systemctl restart vtrex.service; then
        log "vtrex.service started (headless daemon)"
    else
        log "NOTE: vtrex.service did not start cleanly — inspect: systemctl status vtrex.service"
    fi
elif command -v systemctl >/dev/null 2>&1; then
    # systemd not PID 1 (container/chroot): enable still works offline
    # (it writes the multi-user.target symlinks), start/stop do not.
    if systemctl enable vtrex.service; then
        log "vtrex.service enabled offline (systemd is not running here — it starts on a systemd boot)"
    else
        log "WARNING: offline systemctl enable failed — run: systemctl enable --now vtrex.service"
    fi
else
    log "systemctl not present — unit installed; enable it on a systemd system"
fi

print_hints
exit 0
