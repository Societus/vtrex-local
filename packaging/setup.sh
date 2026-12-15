#!/usr/bin/env bash
# setup.sh — vtrex per-user installer (Linux & macOS). Windows: setup.ps1.
#
# What it does, in order:
#   1. Detect OS + architecture and install the vtrex binary into
#      ~/.local/bin (no root, no sudo).
#   2. Ask how you want the manuals:
#        [1] Direct download — the MD subset (~787 MB, one self-contained
#            zip) from the T.REX ARMS download-all page; verified against
#            the vault's own SHA256SUMS manifest, then verified again per
#            file by vtrex itself (sha256 vs index.csv, quarantine on
#            mismatch).
#        [2] Torrent file — save the .torrent for the full ~108 GB
#            collection to your Desktop (sha256-verified against the hash
#            the download-all page publishes) and let your own client
#            fetch what you select.
#   3. Point vtrex at the corpus and drive verify -> extract ->
#      build-index through the daemon's control API. (The `vtrex verify`
#      CLI verbs are C0 stubs; the control API is the real path — see
#      src/control.rs: POST /api/<action>, progress via GET /api/status
#      action.phase/done/total/message, phases "done"/"failed" terminal.)
#   4. Print the MCP URL and per-client connection hints.
#
# Usage:
#   bash setup.sh                      interactive
#   bash setup.sh --corpus-direct      skip the ask; download the MD subset
#   bash setup.sh --corpus-torrent     skip the ask; drop the torrent on the Desktop
#   bash setup.sh --corpus-dir DIR     index an existing corpus root (needs MD/ + index.csv)
#   bash setup.sh --corpus-only        prepare the corpus, stop before config/index
#   bash setup.sh --bin FILE           install a local binary instead of downloading
#   bash setup.sh --force-download     re-download even if the corpus exists
#
# Env:  VTREX_BIN_URL          explicit binary URL (takes precedence over the
#                                  release pattern below)
#       VTREX_BIN_DIR          install dir (default ~/.local/bin)
#       VTREX_CORPUS_HOME      where downloads land (default ~/trex-vault)
#       VTREX_VAULT_VERSION    vault release (default 2026-11)
#
# Idempotent: re-running re-verifies and re-indexes; nothing is deleted.
# Needs: bash, curl or wget, unzip, sha256sum or shasum. No jq, no root.
#
# Binary source: --bin FILE, VTREX_BIN_URL, else the Forgejo release
# pattern for v0.1.0. Until that release is published the download fails
# with a clear message — this script never invents a URL it has not seen.
set -u

VAULT_VERSION="${VTREX_VAULT_VERSION:-2026-11}"
VAULT_BASE="https://files.trex-arms.com/vault/$VAULT_VERSION"
MD_ZIP_NAME="FieldManualVault_MD_$VAULT_VERSION.zip"
MD_ZIP_URL="$VAULT_BASE/$MD_ZIP_NAME"
TORRENT_NAME="FieldManualVault_$VAULT_VERSION.torrent"
TORRENT_URL="$VAULT_BASE/$TORRENT_NAME"
# SHA-256 of the torrent file as published on the download-all page
# (https://www.trex-arms.com/field-manual-vault/download, fetched 2026-12-15).
TORRENT_SHA256="e3bd94f1e1d2f0ba40007718fdb52a863379f8333f74a2007c7caaf381204bb9"
# ZIM (Kiwix) torrent, same page — mentioned for completeness, never downloaded here.
ZIM_TORRENT_URL="$VAULT_BASE/field-manual-vault_eng_$VAULT_VERSION.zim.torrent"

RELEASE_BASE="https://base.societus.club/societus/vtrex-local/releases/download/v0.1.0"
CORPUS_HOME="${VTREX_CORPUS_HOME:-$HOME/trex-vault}"
BIN_DIR="${VTREX_BIN_DIR:-$HOME/.local/bin}"
DATA_DIR="$HOME/.local/share/fmv"

BIN_FILE=""
CORPUS_DIR_ARG=""
MODE=""
CORPUS_ONLY=""
FORCE_DOWNLOAD=""

die() { echo "setup.sh: $*" >&2; exit 1; }
log() { echo "setup.sh: $*"; }

usage() {
    cat <<'USAGE'
setup.sh — vtrex per-user installer (Linux & macOS). Windows: setup.ps1.

  (no flags)        interactive: asks direct-download vs torrent-to-Desktop
  --corpus-direct   download the MD subset (~787 MB) from the download-all page
  --corpus-torrent  save the full-collection .torrent to your Desktop
  --corpus-dir DIR  index an existing corpus root (must contain MD/ + index.csv)
  --corpus-only     prepare the corpus, stop before config/daemon/index
  --bin FILE        install a local vtrex binary instead of downloading
  --force-download  re-download even if the corpus already exists
  -h, --help        this text

Env: VTREX_BIN_URL, VTREX_BIN_DIR (~/.local/bin), VTREX_CORPUS_HOME
(~/trex-vault), VTREX_VAULT_VERSION (2026-11).

One-liner shape (once a release is published):
  curl -fsSL <host>/setup.sh | bash
USAGE
}

# --- arguments ---------------------------------------------------------------
while [ $# -gt 0 ]; do
    case "$1" in
        --bin)           shift; [ $# -gt 0 ] || die "--bin needs a file"; BIN_FILE="$1" ;;
        --corpus-dir)    shift; [ $# -gt 0 ] || die "--corpus-dir needs a path"; CORPUS_DIR_ARG="$1" ;;
        --corpus-direct) MODE="direct" ;;
        --corpus-torrent) MODE="torrent" ;;
        --corpus-only)   CORPUS_ONLY="1" ;;
        --force-download) FORCE_DOWNLOAD="1" ;;
        -h|--help)       usage; exit 0 ;;
        *)               die "unknown argument: $1 (see --help)" ;;
    esac
    shift
done

# --- OS + architecture -------------------------------------------------------
OS="$(uname -s | tr 'A-Z' 'a-z')"
ARCH="$(uname -m)"
case "$OS" in
    linux)
        case "$ARCH" in
            x86_64)  TRIPLE="x86_64-unknown-linux-musl" ;;
            aarch64|arm64)
                die "aarch64 Linux binaries are not published yet (x86_64 only so far) — build from source or pass --bin FILE" ;;
            *) die "unsupported architecture: $ARCH" ;;
        esac ;;
    darwin)
        case "$ARCH" in
            arm64)  TRIPLE="aarch64-apple-darwin" ;;
            x86_64) TRIPLE="x86_64-apple-darwin" ;;
            *) die "unsupported architecture: $ARCH" ;;
        esac ;;
    *) die "this script covers Linux and macOS (found: $OS). Windows: use setup.ps1." ;;
esac

have() { command -v "$1" >/dev/null 2>&1; }
FETCH=""
if have curl; then FETCH="curl"
elif have wget; then FETCH="wget"
fi
[ -n "$FETCH" ] || die "need curl or wget to download anything"

# --- 1. binary ---------------------------------------------------------------
install_binary() {
    mkdir -p "$BIN_DIR" || die "cannot create $BIN_DIR"
    DEST="$BIN_DIR/vtrex"
    # Idempotent re-runs: a working install stays unless an explicit source
    # is given (no release host exists yet, so a blind re-download would die).
    if [ -x "$DEST" ] && [ -z "$BIN_FILE" ] && [ -z "${VTREX_BIN_URL:-}" ]; then
        log "$DEST already installed — keeping it (pass --bin FILE or VTREX_BIN_URL to replace)"
        return 0
    fi
    if [ -n "$BIN_FILE" ]; then
        [ -f "$BIN_FILE" ] || die "--bin file not found: $BIN_FILE"
        cp "$BIN_FILE" "$DEST" || die "copy failed"
    else
        URL="${VTREX_BIN_URL:-$RELEASE_BASE/vtrex-$TRIPLE}"
        TMP="$BIN_DIR/.vtrex.download.$$"
        log "downloading binary from $URL"
        if [ "$FETCH" = "curl" ]; then
            curl -fsSL --retry 3 --max-time 900 -o "$TMP" "$URL" || {
                rm -f "$TMP"
                die "binary download failed from $URL — if the v0.1.0 release is not published yet, pass --bin FILE or set VTREX_BIN_URL=..."
            }
        else
            wget -qO "$TMP" "$URL" || {
                rm -f "$TMP"
                die "binary download failed from $URL — if the v0.1.0 release is not published yet, pass --bin FILE or set VTREX_BIN_URL=..."
            }
        fi
        [ -s "$TMP" ] || { rm -f "$TMP"; die "downloaded file is empty"; }
        # An HTML error page is not a binary; a real vtrex ELF/Mach-O starts with magic we can check cheaply.
        case "$OS" in
            linux)  head -c 4 "$TMP" | grep -q $'\x7fELF' || { rm -f "$TMP"; die "downloaded file is not a Linux binary"; } ;;
            darwin) head -c 4 "$TMP" | od -An -tx1 | tr -d ' \n' | grep -Eq '^(cffa|feed|cafe)' || { rm -f "$TMP"; die "downloaded file is not a macOS binary"; } ;;
        esac
        mv "$TMP" "$DEST" || { rm -f "$TMP"; die "install copy failed"; }
    fi
    chmod 0755 "$DEST" || die "chmod failed"
    log "installed $DEST ($TRIPLE)"
    case ":$PATH:" in
        *":$BIN_DIR:"*) ;;
        *) log "note: $BIN_DIR is not on PATH — add it, or invoke $DEST directly" ;;
    esac
}
install_binary
VTREX="$BIN_DIR/vtrex"

# --- 2. corpus mode ----------------------------------------------------------
if [ -n "$CORPUS_DIR_ARG" ]; then
    MODE="dir"
elif [ -z "$MODE" ]; then
    if [ -e /dev/tty ] && [ -t 0 ]; then
        echo
        echo "How do you want the manuals?"
        echo "  [1] Direct download — MD subset (~787 MB) from the T.REX download-all"
        echo "      page; self-contained zip, manifest-verified, then per-file verified"
        echo "      by vtrex (default)"
        echo "  [2] Torrent file — save the full-collection .torrent (~108 GB) to your"
        echo "      Desktop; your own client fetches whatever you select"
        printf 'Choose [1/2] (default 1, 120s timeout): '
        ANSWER=""
        if read -r -t 120 ANSWER </dev/tty; then
            case "$ANSWER" in
                2*) MODE="torrent" ;;
                *)  MODE="direct" ;;
            esac
        else
            MODE="direct"
            log "no answer at the prompt (timeout or closed tty) — defaulting to direct download"
        fi
    else
        MODE="direct"
        log "no interactive tty — defaulting to direct download"
    fi
fi

sha256_of() {  # $1 = file; prints lowercase hex digest
    if have sha256sum; then sha256sum "$1" | cut -d' ' -f1
    elif have shasum; then shasum -a 256 "$1" | cut -d' ' -f1
    else die "no sha256 tool (sha256sum/shasum) — cannot verify downloads"; fi
}

# --- option 2: torrent to Desktop --------------------------------------------
corpus_torrent() {
    DESK="$HOME/Desktop"
    [ -d "$DESK" ] || { DESK="$HOME"; log "no Desktop directory found — placing the torrent in $DESK instead"; }
    DEST="$DESK/$TORRENT_NAME"
    log "downloading $TORRENT_URL (~600 KB)"
    if [ "$FETCH" = "curl" ]; then
        curl -fsSL --max-time 300 -o "$DEST.part" "$TORRENT_URL" || { rm -f "$DEST.part"; die "torrent download failed"; }
    else
        wget -qO "$DEST.part" "$TORRENT_URL" || { rm -f "$DEST.part"; die "torrent download failed"; }
    fi
    GOT="$(sha256_of "$DEST.part")"
    if [ "$GOT" != "$TORRENT_SHA256" ]; then
        rm -f "$DEST.part"
        die "torrent sha256 mismatch (got $GOT) — deleted the file; retry, or fetch it from the download-all page"
    fi
    mv "$DEST.part" "$DEST"
    log "saved $DEST (sha256 verified)"
    cat <<INSTRUCTIONS

Next steps (in your torrent client — qBittorrent, Transmission 4, Deluge 2, BiglyBT):
  1. Open the .torrent file just saved to your Desktop.
  2. DESELECT PDF/ and EPUB/ — keep MD/, citation-map/, index.csv and
     SHA256SUMS (README.md optional). That subset is ~1-3 GB of the ~108 GB.
  3. After the download finishes, index it with vtrex:
       bash setup.sh --corpus-dir "<folder containing MD/ and index.csv>"
  (Prefer the Kiwix ZIM instead? It is a separate torrent on the same page:
   $ZIM_TORRENT_URL)

vtrex itself is installed and ready — indexing happens once the corpus lands.
INSTRUCTIONS
    exit 0
}

# --- option 1: direct download -----------------------------------------------
corpus_direct() {
    ROOT="$CORPUS_HOME/FieldManualVault"
    if [ -d "$ROOT/MD" ] && [ -f "$ROOT/index.csv" ] && [ -z "$FORCE_DOWNLOAD" ]; then
        log "corpus already present at $ROOT — skipping download (--force-download to redo)"
        CORPUS_ROOT="$ROOT"
        return
    fi
    mkdir -p "$CORPUS_HOME/download" || die "cannot create $CORPUS_HOME/download"
    ZIP="$CORPUS_HOME/download/$MD_ZIP_NAME"
    if [ -s "$ZIP" ] && [ -z "$FORCE_DOWNLOAD" ]; then
        log "zip already downloaded: $ZIP"
    else
        log "downloading $MD_ZIP_URL (~787 MB)"
        if [ "$FETCH" = "curl" ]; then
            curl -fSL --retry 3 -o "$ZIP.part" "$MD_ZIP_URL" || { rm -f "$ZIP.part"; die "MD zip download failed"; }
        else
            wget -O "$ZIP.part" "$MD_ZIP_URL" || { rm -f "$ZIP.part"; die "MD zip download failed"; }
        fi
        mv "$ZIP.part" "$ZIP" || { rm -f "$ZIP.part"; die "cannot finalize $ZIP"; }
        log "download complete"
    fi
    have unzip || die "unzip not found — install it, or extract $ZIP manually into $CORPUS_HOME"
    log "extracting into $CORPUS_HOME ..."
    unzip -q "$ZIP" -d "$CORPUS_HOME" || die "extraction failed (zip may be corrupt — delete $ZIP and re-run)"
    [ -d "$ROOT/MD" ] || die "expected $ROOT/MD after extraction — zip layout changed?"
    [ -f "$ROOT/index.csv" ] || die "expected $ROOT/index.csv after extraction"
    verify_manifest "$ROOT"
    CORPUS_ROOT="$ROOT"
}

# Verify every manifest entry whose file exists (the manifest covers the whole
# torrent; PDF/EPUB entries are simply not present and are skipped — this is
# the --ignore-missing behaviour the download page itself recommends).
verify_manifest() {
    ROOT="$1"
    MAN="$ROOT/SHA256SUMS"
    [ -f "$MAN" ] || { log "no SHA256SUMS manifest — vtrex verify (vs index.csv) is still the gate"; return 0; }
    HASH_CMD=""
    if have sha256sum; then HASH_CMD="sha256sum"
    elif have shasum; then HASH_CMD="shasum -a 256"
    else log "no sha256 tool — skipping manifest pre-check"; return 0; fi
    LIST="$(mktemp)" || die "mktemp failed"
    # Manifest lines look like "<hash> *<path>" (path may contain spaces).
    ( cd "$ROOT" && while IFS= read -r line; do
        [ -n "$line" ] || continue
        h="${line%% *}"
        p="${line#* }"
        p="${p#\*}"
        [ -e "$p" ] && printf '%s  %s\n' "$h" "$p"
    done < "$MAN" > "$LIST" )
    TOTAL="$(wc -l < "$LIST" | tr -d ' ')"
    if [ "$TOTAL" -eq 0 ]; then
        rm -f "$LIST"; log "manifest listed no present files — nothing to pre-check"; return 0
    fi
    log "manifest pre-check: hashing $TOTAL present files ..."
    FAILS="$( cd "$ROOT" && $HASH_CMD -c "$LIST" 2>&1 | grep -c 'FAILED' || true)"
    rm -f "$LIST"
    if [ "$FAILS" -ne 0 ]; then
        die "$FAILS of $TOTAL manifest files FAILED — the zip download is corrupt; delete $ZIP and re-run"
    fi
    log "manifest OK: $TOTAL files verified"
}

# --- run the chosen corpus path ----------------------------------------------
case "$MODE" in
    torrent) corpus_torrent ;;   # exits
    dir)
        [ -d "$CORPUS_DIR_ARG/MD" ] || die "--corpus-dir must contain MD/ (got: $CORPUS_DIR_ARG)"
        [ -f "$CORPUS_DIR_ARG/index.csv" ] || die "--corpus-dir must contain index.csv (got: $CORPUS_DIR_ARG)"
        CORPUS_ROOT="$CORPUS_DIR_ARG"
        ;;
    direct)  corpus_direct ;;
    *) die "internal: unresolved corpus mode" ;;
esac

if [ -n "$CORPUS_ONLY" ]; then
    log "corpus ready at $CORPUS_ROOT (--corpus-only: stopping before config/daemon/index)"
    log "index it later with:  bash setup.sh --corpus-dir $CORPUS_ROOT"
    exit 0
fi

# --- 3. config + daemon + actions --------------------------------------------
"$VTREX" config set corpus_path "$CORPUS_ROOT" >/dev/null 2>&1 \
    || die "vtrex config set corpus_path failed — run '$VTREX config set corpus_path $CORPUS_ROOT' manually"
log "corpus_path set to $CORPUS_ROOT"

PORT="$(sed -n '/^\[mcp\]/,/^\[/p' "$DATA_DIR/config.toml" 2>/dev/null | sed -n 's/^port[[:space:]]*=[[:space:]]*\([0-9][0-9]*\).*/\1/p' | head -1)"
PORT="${PORT:-8420}"
BASE="http://127.0.0.1:$PORT"

mkdir -p "$DATA_DIR" || die "cannot create $DATA_DIR"
if curl -fsS --max-time 5 "$BASE/healthz" >/dev/null 2>&1; then
    log "daemon already running at $BASE"
else
    log "starting daemon (log: $DATA_DIR/serve.log) ..."
    ( "$VTREX" serve >> "$DATA_DIR/serve.log" 2>&1 & echo $! > "$DATA_DIR/vtrex.pid" )
    i=0
    while [ $i -lt 30 ]; do
        sleep 1
        if curl -fsS --max-time 3 "$BASE/healthz" >/dev/null 2>&1; then
            log "daemon up at $BASE (pid $(cat "$DATA_DIR/vtrex.pid" 2>/dev/null))"
            break
        fi
        i=$((i+1))
    done
    curl -fsS --max-time 3 "$BASE/healthz" >/dev/null 2>&1 || die "daemon did not start — check $DATA_DIR/serve.log"
fi

have curl || die "the indexing step needs curl (control API)"

wait_action() {  # $1 = action name, $2 = timeout seconds
    A="$1"; TMO="$2"; ELAPSED=0; LAST=""
    CODE="$(curl -s -o /dev/null -w '%{http_code}' --max-time 15 -X POST "$BASE/api/$A")"
    case "$CODE" in
        202) : ;;
        409) die "another vtrex action is already running — let it finish (vtrex tui, or GET $BASE/api/status) and re-run" ;;
        *)   die "POST /api/$A returned HTTP $CODE" ;;
    esac
    # run_action sets phase "loading" first; a brief settle avoids racing a
    # stale "done" left by the previous action.
    sleep 2
    while [ "$ELAPSED" -lt "$TMO" ]; do
        sleep 3; ELAPSED=$((ELAPSED+3))
        S="$(curl -s --max-time 8 "$BASE/api/status")" || { log "  status poll failed — retrying"; continue; }
        PHASE="$(printf '%s' "$S" | grep -o '"phase"[[:space:]]*:[[:space:]]*"[^"]*"' | head -1 | sed 's/.*"\([^"]*\)"$/\1/')"
        [ -n "$PHASE" ] || PHASE="unknown"
        if [ "$PHASE" != "$LAST" ]; then
            MSG="$(printf '%s' "$S" | grep -o '"message"[[:space:]]*:[[:space:]]*"[^"]*"' | head -1 | sed 's/.*"\([^"]*\)"$/\1/')"
            DONE_N="$(printf '%s' "$S" | grep -o '"done"[[:space:]]*:[[:space:]]*[0-9]*' | head -1 | grep -o '[0-9]*$')"
            TOTAL_N="$(printf '%s' "$S" | grep -o '"total"[[:space:]]*:[[:space:]]*[0-9]*' | head -1 | grep -o '[0-9]*$')"
            log "  [$A] $PHASE${DONE_N:+ ($DONE_N/$TOTAL_N)}${MSG:+ — $MSG}"
            LAST="$PHASE"
        fi
        case "$PHASE" in
            done)   return 0 ;;
            failed) die "action '$A' failed${MSG:+: $MSG} — see $DATA_DIR/serve.log" ;;
        esac
    done
    die "action '$A' timed out after ${TMO}s — check the daemon"
}

log "running verify (sha256 of every manual vs index.csv; ~30 s for 6,472 pubs) ..."
wait_action verify 900
log "running extract (family zips -> md/; ~15 s) ..."
wait_action extract 1800
log "running build-index (SQLite FTS5; ~2 min) ..."
wait_action build-index 3600

# --- 4. hints -----------------------------------------------------------------
READY="$(curl -s --max-time 8 "$BASE/api/status" | grep -o '"ready"[[:space:]]*:[[:space:]]*[a-z]*' | head -1 | grep -o '[a-z]*$')"
cat <<HINTS

==============================================================
vtrex is ready (status: ${READY:-unknown}).

  Corpus:   $CORPUS_ROOT
  Daemon:   $BASE  (log: $DATA_DIR/serve.log)
  Docs:     $BASE/docs
  TUI:      $VTREX tui
  MCP:      $BASE/mcp
  Hermes:   hermes config set mcp_servers.fmv_local.url $BASE/mcp
  Clients:  curl $BASE/api/connect   (per-client snippets:
            Hermes / Claude / ChatGPT / Grok / generic)
  Stop:     kill \$(cat $DATA_DIR/vtrex.pid 2>/dev/null)   # or by port-owner pid
==============================================================
HINTS