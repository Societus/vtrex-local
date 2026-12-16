#!/bin/sh
# build-deb.sh — hand-rolled .deb assembly for vtrex (card C9, step 1).
#
# WHY HAND-ROLLED INSTEAD OF FPM (the card asks for the justification):
#   - The CI runner image (alpine 3.21 + baked rust toolchain) has no Ruby;
#     fpm is a Ruby gem. Installing ruby+fpm into the job would be heavier
#     than the thing being packaged, and the card forbids rebuilding the
#     shared image.
#   - A .deb is a trivial container: an `ar` archive of three members
#     (debian-binary, control.tar.gz, data.tar.gz). Every tool needed here
#     (ar, tar, gzip, du, cp, mktemp) ships in the alpine base (busybox)
#     and on every Debian/Ubuntu host (coreutils/dpkg-dev).
#   - Zero new dependencies, auditable end to end, reproducible on any
#     Linux box. Packaging scripts are not crate dependencies (card
#     constraint 2 — the §2 allowlist is untouched).
#
# The package layout (card step 1; remote-bind card step 6 moved the unit
# to the deb-convention /usr/lib path):
#   /usr/bin/vtrex                          the binary, mode 0755
#   /usr/lib/systemd/system/vtrex.service   ExecStart=/usr/bin/vtrex serve,
#                                           Restart=on-failure, WantedBy=multi-user.target
#   postinst  detect-then-ask for the management surface; under
#             DEBIAN_FRONTEND=noninteractive it MUST default management=tui
#             and log it — never hang on a prompt in an automated context.
#   postrm    stop/disable/daemon-reload on remove/purge. User data is
#             never touched (spec §10: config.toml is precious).
#
# Both build variants are packaged from the same script (card step 4):
#   headless (default features) -> vtrex_<ver>_<arch>.deb
#   gui (--features gui)        -> vtrex_<ver>_<arch>_gui.deb
# Same package name/version/arch (they are alternative builds of one
# product; the artifact filename carries the variant).
#
# Usage:
#   build-deb.sh --binary PATH [--variant headless|gui]
#                [--outdir DIR] [--version X.Y.Z] [--arch ARCH]
#
# POSIX sh only — runs under dash (Debian/Ubuntu), busybox ash (alpine
# runners), and bash.
set -u

REPO="$(cd "$(dirname "$0")/.." && pwd)" || exit 1

die() { echo "build-deb: $*" >&2; exit 1; }

usage() {
    cat <<'USAGE'
usage: build-deb.sh --binary PATH [--variant headless|gui]
                    [--outdir DIR] [--version X.Y.Z] [--arch ARCH]

  --binary PATH     the built vtrex binary to package (required)
  --variant NAME    headless (default) or gui — changes the Description
                    and the artifact filename suffix only
  --outdir DIR      output directory (default: <repo>/dist/deb)
  --version VER     package version (default: parsed from Cargo.toml)
  --arch ARCH       dpkg architecture (default: mapped from uname -m)
USAGE
}

BINARY=""
VARIANT="headless"
OUTDIR=""
VERSION=""
ARCH=""

while [ $# -gt 0 ]; do
    case "$1" in
        --binary)
            shift
            [ $# -gt 0 ] || die "--binary needs a path"
            BINARY="$1"
            ;;
        --variant)
            shift
            [ $# -gt 0 ] || die "--variant needs headless|gui"
            VARIANT="$1"
            ;;
        --outdir)
            shift
            [ $# -gt 0 ] || die "--outdir needs a path"
            OUTDIR="$1"
            ;;
        --version)
            shift
            [ $# -gt 0 ] || die "--version needs a value"
            VERSION="$1"
            ;;
        --arch)
            shift
            [ $# -gt 0 ] || die "--arch needs a value"
            ARCH="$1"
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

[ -n "$BINARY" ] || { usage >&2; die "--binary is required"; }
[ -f "$BINARY" ] || die "binary not found: $BINARY"
[ -x "$BINARY" ] || die "binary is not executable: $BINARY"
case "$VARIANT" in
    headless | gui) ;;
    *) die "--variant must be headless or gui (got: $VARIANT)" ;;
esac

# Version: explicit --version wins; else the Cargo.toml package version
# (single source of truth — never hand-maintained).
if [ -z "$VERSION" ]; then
    VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/Cargo.toml" | head -1)"
    [ -n "$VERSION" ] || die "could not parse version from Cargo.toml (pass --version)"
fi

# Architecture: explicit --arch wins; else map uname -m to dpkg terms.
if [ -z "$ARCH" ]; then
    case "$(uname -m)" in
        x86_64) ARCH=amd64 ;;
        aarch64) ARCH=arm64 ;;
        *) die "unmapped architecture: $(uname -m) (pass --arch explicitly)" ;;
    esac
fi

# Depends: declare libc6 unless the binary is statically linked (the
# musl CI builds are static; a gnu build needs libc6, which every
# Debian/Ubuntu carries). ldd is the honest probe available everywhere.
DEPENDS="libc6"
if command -v ldd >/dev/null 2>&1; then
    if ldd "$BINARY" 2>&1 | grep -q "statically linked\|not a dynamic executable"; then
        DEPENDS=""
    fi
fi

# Artifact name: the variant rides in the filename; the package metadata
# (name/version/arch) is identical for both (alternative builds).
if [ "$VARIANT" = gui ]; then
    ARTIFACT="vtrex_${VERSION}_${ARCH}_gui.deb"
else
    ARTIFACT="vtrex_${VERSION}_${ARCH}.deb"
fi
[ -n "$OUTDIR" ] || OUTDIR="$REPO/dist/deb"

TMP="$(mktemp -d)" || die "mktemp failed"
trap 'rm -rf "$TMP"' EXIT INT TERM

DATA="$TMP/data"
CTL="$TMP/ctl"
mkdir -p "$DATA/usr/bin" "$DATA/usr/lib/systemd/system" "$CTL/DEBIAN" ||
    die "staging mkdir failed"

# --- payload ---------------------------------------------------------------
cp "$BINARY" "$DATA/usr/bin/vtrex" || die "copy binary failed"
chmod 0755 "$DATA/usr/bin/vtrex" || die "chmod binary failed"

[ -f "$REPO/packaging/vtrex.service" ] || die "missing packaging/vtrex.service"
cp "$REPO/packaging/vtrex.service" "$DATA/usr/lib/systemd/system/vtrex.service" ||
    die "copy unit failed"
chmod 0644 "$DATA/usr/lib/systemd/system/vtrex.service" || die "chmod unit failed"

# --- control metadata ------------------------------------------------------
{
    echo "Package: vtrex"
    echo "Version: $VERSION"
    echo "Architecture: $ARCH"
    echo "Maintainer: societus <societus@base.societus.club>"
    echo "Section: utils"
    echo "Priority: optional"
    if [ -n "$DEPENDS" ]; then
        echo "Depends: $DEPENDS"
    fi
    echo "Description: Field Manual Vault: local corpus daemon (MCP + control API + docs)."
    echo " One Rust binary: a headless daemon over a local Markdown field-manual"
    echo " corpus, with CLI/TUI/GUI management surfaces. Ships /usr/bin/vtrex and"
    echo " the systemd unit vtrex.service (headless-first-class; install detection"
    echo " picks the management surface only)."
    if [ "$VARIANT" = gui ]; then
        echo " GUI-feature build: adds the egui 'vtrex gui' management surface."
    else
        echo " Default (headless) build."
    fi
} >"$CTL/DEBIAN/control" || die "control write failed"

# Installed-Size: the data tree in KB (dpkg convention).
SIZE_KB="$(du -sk "$DATA" | cut -f1)" || die "du failed"
[ -n "$SIZE_KB" ] || die "empty Installed-Size"
echo "Installed-Size: $SIZE_KB" >>"$CTL/DEBIAN/control"

# --- maintainer scripts (card step 1: postinst never hangs) ----------------
cat <<'POSTINST_EOF' >"$CTL/DEBIAN/postinst"
#!/bin/sh
# vtrex .deb postinst (card C9; spec §9 detect-then-ask).
#
# HARD RULE (card C9 step 1): under DEBIAN_FRONTEND=noninteractive this
# script MUST NOT prompt — it defaults management=tui, logs that choice,
# and continues. It also never prompts unless a real tty exists, so no
# automated context (apt, cloud-init, Ansible, a piped harness) can hang
# on a prompt here.
set -u

case "$1" in
    configure | upgrade) ;;
    *) exit 0 ;; # abort-upgrade/failed-upgrade/triggered: nothing to do
esac

log() { echo "vtrex: $*"; }

# --- 1. detect (spec §9; same probes as src/environment.rs) ---------------
if [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${DISPLAY:-}" ]; then
    DISPLAY_FOUND=1
else
    DISPLAY_FOUND=0
fi

# --- 2. ask (or don't) -----------------------------------------------------
# Prompt only when ALL of: not noninteractive, a display exists, a tty.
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
    # -t bounds the wait so even a tty nobody answers cannot hang the
    # configure step; timeout/invalid falls back to the display's
    # recommended surface (a GUI would have somewhere to draw).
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

# --- 3. record the choice (spec §9: config.toml) ---------------------------
# dpkg's environment for maintainer scripts is minimal; the daemon's data
# dir resolves from HOME (spec §10) and the unit pins HOME=/root — set it
# explicitly so the record lands in exactly the file the service reads.
# Recorded via the installed binary itself (no schema duplication in
# shell). A failure here is a warning, never fatal: the package is
# installed and the preference is re-settable (spec §9).
HOME=/root
export HOME
if [ -x /usr/bin/vtrex ]; then
    if /usr/bin/vtrex config set management "$SURFACE"; then
        log "recorded management=$SURFACE (config.toml)"
    else
        log "WARNING: could not record management=$SURFACE — set it later with: vtrex config set management $SURFACE"
    fi
else
    log "WARNING: /usr/bin/vtrex not executable — skipped the management record"
fi

# --- 4. enable + start the unit (spec §9: systemd starts the daemon) ------
# Tolerant by design: a service that will not start is reported, not
# fatal — the package itself installed cleanly.
if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
    if systemctl daemon-reload && systemctl enable vtrex.service; then
        log "vtrex.service enabled (systemd)"
    else
        log "WARNING: systemctl enable failed — run: systemctl enable --now vtrex.service"
    fi
    if systemctl restart vtrex.service; then
        log "vtrex.service started (headless daemon; Restart=on-failure)"
    else
        log "NOTE: vtrex.service did not start cleanly — inspect: systemctl status vtrex.service"
    fi
elif command -v systemctl >/dev/null 2>&1; then
    # systemd not PID 1 (container/chroot): enable still works offline
    # (it writes the multi-user.target symlinks), start/stop do not.
    if systemctl enable vtrex.service; then
        log "vtrex.service enabled offline (systemd is not running here — it will start on a systemd boot)"
    else
        log "WARNING: offline systemctl enable failed — run: systemctl enable --now vtrex.service"
    fi
else
    log "systemctl not present — unit installed at /usr/lib/systemd/system/vtrex.service; enable it on a systemd system"
fi

exit 0
POSTINST_EOF
chmod 0755 "$CTL/DEBIAN/postinst" || die "chmod postinst failed"

cat <<'POSTRM_EOF' >"$CTL/DEBIAN/postrm"
#!/bin/sh
# vtrex .deb postrm (card C9): stop + disable + forget the unit on
# remove/purge. The unit FILE itself is a package-owned data file, so
# dpkg removes it — this script only tells systemd to let go.
#
# USER DATA IS NEVER TOUCHED: config.toml / md/ / index/ / state/ /
# quarantine/ live in the operator's data dir (spec §10: config.toml is
# precious). The package does not own that tree and purge must not
# delete it.
set -u

case "$1" in
    remove | purge | abort-upgrade | abort-remove | abort-deconfigure | failed-upgrade)
        if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
            systemctl stop vtrex.service >/dev/null 2>&1 || true
            systemctl disable vtrex.service >/dev/null 2>&1 || true
            systemctl daemon-reload >/dev/null 2>&1 || true
        fi
        ;;
esac

exit 0
POSTRM_EOF
chmod 0755 "$CTL/DEBIAN/postrm" || die "chmod postrm failed"

# --- archives ---------------------------------------------------------------
# Tar members must carry root:root ownership (install hygiene: files under
# /usr/bin and /usr/lib/systemd must not be owned by whoever built the package;
# dpkg preserves archive ownership). GNU tar supports --owner/--group;
# busybox tar does not need them — CI runs as root, so members default to
# root-owned there. Detect the capability, never assume.
TAR_OWNER_OPTS=""
if tar --owner=0 --group=0 -cf /dev/null --files-from /dev/null 2>/dev/null; then
    TAR_OWNER_OPTS="--owner=0 --group=0"
fi

# debian-binary: the ar-format version string (policy: "2.0").
printf '2.0\n' >"$TMP/debian-binary" || die "debian-binary write failed"

# control.tar.gz: members at the archive root (the on-disk DEBIAN/ prefix
# is a dpkg-deb input convention, not an archive convention).
# shellcheck disable=SC2086  # intentional word-splitting of the opt string
tar $TAR_OWNER_OPTS -czf "$TMP/control.tar.gz" -C "$CTL/DEBIAN" control postinst postrm ||
    die "control tar failed"

# data.tar.gz: "./"-prefixed members (policy for data archives).
# shellcheck disable=SC2086
tar $TAR_OWNER_OPTS -czf "$TMP/data.tar.gz" -C "$DATA" . || die "data tar failed"

# The .deb itself: an ar archive, member order per policy.
mkdir -p "$OUTDIR" || die "cannot create outdir: $OUTDIR"
OUT="$OUTDIR/$ARTIFACT"
ar rc "$TMP/vtrex.deb" "$TMP/debian-binary" "$TMP/control.tar.gz" "$TMP/data.tar.gz" ||
    die "ar failed (is 'ar' installed? busybox ships it; Debian/Ubuntu need binutils)"
mv "$TMP/vtrex.deb" "$OUT" || die "move to outdir failed"

echo "build-deb: wrote $OUT ($(wc -c <"$OUT") bytes)"
echo "build-deb: variant=$VARIANT package=vtrex version=$VERSION arch=$ARCH depends=${DEPENDS:-<none>}"