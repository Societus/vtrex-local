<p align="center">
  <img src="assets/banner.jpg" alt="vtrex - local MCP server for the T.REX ARMS Field Manual Vault" width="100%" />
</p>

<h1 align="center">vtrex</h1>

<p align="center">
  <strong>A single-binary local server that answers field-manual questions over MCP: keyword search across 6,472 public-domain US military manuals, with quoted text, edition status, and links back to the Vault. No cloud calls unless you point it at your own model endpoint.</strong>
</p>

<p align="center">
  <a href="#mcp-tools"><img src="https://img.shields.io/badge/MCP-Compatible-e5a93c?style=for-the-badge&labelColor=0d1117" alt="MCP Compatible" /></a>
  <a href="#what-this-is"><img src="https://img.shields.io/badge/Corpus-6%2C472%20manuals-7aa889?style=for-the-badge&labelColor=0d1117" alt="6,472 manuals" /></a>
  <a href="#quick-start"><img src="https://img.shields.io/badge/macOS%20%7C%20Linux%20%7C%20Windows-8b949e?style=for-the-badge&labelColor=0d1117" alt="Platforms" /></a>
  <a href="#limits"><img src="https://img.shields.io/badge/keyword%20%2B%20semantic%20%2B%20ask%20%28v1.2%29-e5a93c?style=for-the-badge&labelColor=0d1117" alt="v1.2 scope" /></a>
</p>

<p align="center">
  <a href="#what-this-is">What this is</a> •
  <a href="#quick-start">Quick Start</a> •
  <a href="#mcp-tools">MCP Tools</a> •
  <a href="#client-configuration">Client Config</a> •
  <a href="#cli-reference">CLI</a> •
  <a href="#architecture">Architecture</a> •
  <a href="#limits">Limits</a>
</p>

---

## What this is

vtrex turns a local copy of the **T.REX ARMS Field Manual Vault** (US military field manuals, doctrinal publications, and technical handbooks) into a fast, offline-first MCP server. One Rust binary. SQLite FTS5 keyword search over the extracted Markdown subset returns matches in milliseconds, each with the publication id, a Vault link, and the passage that matched. Answers quote real text: `read_publication` hands your agent up to ~12,000 characters of Markdown per call, by section heading, by phrase, or from a character offset, so citations stay verifiable.

The four MCP tools and their field names are **identical to the upstream T.REX ARMS vault server**; v1.2 adds two local tools after them (`semantic_search`, `ask_vault`) and leaves the four frozen. That is not a claim but a test: the served input schemas round-trip byte-identical to a recorded upstream capture (`docs/parity/upstream-tools-rev1.json`, enforced in `src/mcp_server.rs`).

Three things worth knowing up front:

- The installer does the heavy lifting: it fetches the corpus for you (direct ~787 MB download of the Markdown subset, or it can save the full-collection ~108 GB torrent to your Desktop for your own client), verifies it against the published manifest, extracts, indexes, and starts the daemon.
- Keyword search needs no model. v1.2 adds semantic search and grounded answers (`semantic_search`, `ask_vault`) on top of a model endpoint you configure yourself; build vectors once with `POST /api/build-embeddings` (TUI key 4). Live-verified 2026-12-15 on a 40-pub ZIM extraction: 13,799 chunks embedded in 18.3 min on a local Ollama endpoint, and every semantic query ranked the expected publication first. Ask mode is live in v1.2; the full-corpus index is a one-time resumable background build (see [Indexing cost](#indexing-cost)).
- It binds `127.0.0.1` by default and makes no external calls unless you configure a `[model]` endpoint (semantic search and ask call it; keyword search never does). The verify gate quarantines mismatched files; it never deletes anything.

## Quick Start

### Install

The one-liner installs the binary, then asks how you want the corpus (direct download or torrent), verifies, extracts, indexes, and leaves you with a running daemon and connection hints.

<details open>
<summary><strong>macOS &amp; Linux (bash / zsh)</strong></summary>

```bash
curl -fsSL https://raw.githubusercontent.com/Societus/vtrex-local/main/packaging/setup.sh | bash
```

</details>

<details>
<summary><strong>Windows (PowerShell 5.1+, no admin rights)</strong></summary>

```powershell
irm https://raw.githubusercontent.com/Societus/vtrex-local/main/packaging/setup.ps1 | iex
```

</details>

The scripts pull the binary from GitHub Releases for the current version. Until a release is tagged, point them at a binary you built or downloaded (`--bin FILE` / `-BinFile`, or `VTREX_BIN_URL`), or build from source (`cargo build --release`). Non-interactive flags skip the corpus question: `--corpus-direct`, `--corpus-torrent`, `--corpus-only`, `--corpus-dir DIR`, `--force-download` (PowerShell: `-CorpusDirect`, `-CorpusTorrent`, etc.). Linux `.deb` packages (headless and gui variants, with a systemd unit) ship alongside the binaries on every release.

Prebuilt binaries attached to each [GitHub Release](https://github.com/Societus/vtrex-local/releases):

| Platform | Architecture | Asset |
| :--- | :--- | :--- |
| **macOS** | Apple Silicon (`arm64`) | `vtrex-aarch64-apple-darwin` |
| **macOS** | Intel (`x86_64`) | `vtrex-x86_64-apple-darwin` |
| **Linux** | `x86_64`, static musl (no libc dependency) | `vtrex-x86_64-unknown-linux-musl` |
| **Linux** | `x86_64`, `.deb` + systemd unit | `vtrex_<version>_amd64*.deb` |
| **Windows** | `x64` | `vtrex-x86_64-pc-windows-gnu.exe` |

Every release also carries a `SHA256SUMS`. Linux `aarch64` binaries are not published yet; the installers will tell you so instead of failing quietly.

### Check it works

```bash
vtrex status                          # readiness, straight from the daemon
curl -s http://127.0.0.1:8420/healthz # corpus size, tool count, version
```

### Point your agent at it

The MCP endpoint is `http://127.0.0.1:8420/mcp` (stateless streamable-HTTP, no session ids). See [Client Configuration](#client-configuration) below, or the daemon's own `GET /api/connect` for current per-client snippets. The human Quickstart renders at `http://127.0.0.1:8420/docs`.

### Run the daemon on a second machine

A remote bind is supported, and the token is required for it. Three settings on the daemon machine, then your agent points across the network.

First, the Host your agent will send goes into `mcp.allowed_hosts` (edit `~/.local/share/fmv/config.toml`; this key is config-file only):

```toml
[mcp]
allowed_hosts = ["daemon.tailnet.ts.net:8420"]
```

Entries are exact hostnames or `host:port` pairs. A bare hostname matches any port. The loopback trio (`localhost`, `127.0.0.1`, `::1`) is always allowed and config can never remove it (the DNS-rebinding fix stays armed).

Second, the token (required for any non-loopback bind; the daemon refuses to start without one and names this exact command):

```bash
vtrex config set mcp.auth_token "a-long-random-string"
```

Third, run the daemon under the systemd unit the .deb ships (`/usr/lib/systemd/system/vtrex.service`) or a supervisor, and enable it once on the daemon machine:

```bash
systemctl enable --now vtrex
```

Point your agent at `http://daemon-host:8420/mcp` with the header `Authorization: Bearer THE-PASSWORD`. Every `/mcp` and `/api/*` call needs it; `/healthz` stays open. To stop a manually-run daemon: `vtrex stop` (Linux/macOS). To set the bind: `vtrex config set mcp.bind "0.0.0.0"` or the machine's LAN IP.

**Claude Code, zero extra infrastructure.** Claude Code can send the Host header itself, so the allowlist can stay loopback. The host part is what matters; the listener accepts `localhost`, `127.0.0.1`, and `::1` with any port:

```bash
claude mcp add --transport http fmv_local http://daemon-host:8420/mcp \
  --header "Host: localhost:8420" \
  --header "Authorization: Bearer THE-PASSWORD"
```

**Clients that cannot override the Host header** (Docker-network setups, observed with Open WebUI): put a small reverse proxy with a Host rewrite on the daemon machine. Caddy, the canonical form:

```
10.0.0.45:8420 {
    reverse_proxy 127.0.0.1:8420 {
        header_up Host 127.0.0.1:8420
    }
}
```

nginx is equivalent (`proxy_set_header Host 127.0.0.1:8420;`). Plain `tailscale serve` still does not work (it forwards a Host header the allowlist rejects). The proxy needs no TLS when it sits on a tailnet or private LAN; front it with TLS before any WAN exposure.

**One debugging gotcha.** Some clients show the 403 Host rejection as a generic "Needs authentication" error. If auth seems to fail while no token is configured, suspect the Host header first.

**The honest framing.** The Host relabel is not access control. The token is, and the daemon makes it impossible to skip: no token, no non-loopback bind.

**Family use (shared password).** Generate one strong password (`openssl rand -base64 24`). Set it once with `vtrex config set mcp.auth_token "THE-PASSWORD"`, list the family hostnames in `allowed_hosts`, and set the bind to `0.0.0.0` or the LAN IP. Every family client sends the same header, `Authorization: Bearer THE-PASSWORD`. Anyone with the password can read the vault and run control actions. Treat it as a household secret, and rotate by re-running the config set command. The daemon stores the token in its config file at mode 0600 and never prints it. The full agent-oriented recipe is in [AI_APPS.md](AI_APPS.md).

## Indexing cost

Semantic search and ask need a vector index: one pass over the corpus, which at this writing (2026-11 ZIM) is 6,471 publications, 2.1 GB of Markdown, 2,117,379 chunks. It is a one-time background build. It resumes where it stops, and after it lands, index updates embed only the new chunks. Keyword search works with no index at all, and the tools answer from whatever slice is already embedded, so you can index one family first and grow from there.

Estimated full-corpus index time by hardware (llama.cpp or Ollama, ~400 tokens per chunk; your numbers will vary):

| Hardware | Full-corpus index time |
| --- | --- |
| 2012-era laptop, 2 cores, CPU only (the prepper case: open firmware, user-replaceable parts) | ~1-3 months continuous; nightly batches spread it over a few months |
| Quadro P2000 (2016 workstation GPU), Ollama | **~25 hours — measured** 2026-12-15 at 23.5 chunks/s |
| Modern mid-range GPU (RTX 3060 class) | ~6-9 hours |
| Modern high-end GPU (RTX 4090 class) | ~1-3 hours |

Asking costs a fraction of indexing: about 10-20 seconds per answer from a 3B model on the measured P2000 box, tens of seconds to a minute on the old laptop's CPU, and milliseconds for keyword search on anything.

A pre-built index download is planned for a future release: one verified index per vault version, built from the official corpus with the default model (nomic-embed-text, 768 dims), hash-pinned like the corpus download, so constrained hardware can skip the first build entirely.

## MCP tools

The four tools below are field-identical to the upstream vault. v1.2 adds two local tools after them:

| Tool | What it does | Arguments |
| :--- | :--- | :--- |
| `search_vault` | Keyword search across titles and full text. Up to 10 publications a page, best first, each with id, Vault link, and the matching passage. | `query` (omit to browse by filters alone), `scope` (`title`/`body`), `branch` (`army`, `usmc`, `navy`, `af`, `joint`), `status` (`active`/`superseded`), `pub_type` (FM, ATP, TC, TM, JP, MCRP, ...), `category`, `function`, `year_min`, `year_max`, `page` |
| `get_publication` | One publication's details: designation, title, edition, status, proponent, purpose, its other editions, its table of contents with page numbers, and links to its Vault page, PDF, and EPUB. | `id` (required) |
| `read_publication` | Up to ~12,000 characters of a publication as Markdown with headings and tables: a section by heading (`find`), words in the text (`find`), or from a character offset (`start`, including a previous answer's continue offset). | `id` (required), `find`, `start` |
| `get_citations` | The publications one publication cites (with how often, and whether the Vault holds them), and the Vault's publications that cite it. | `id` (required) |
| `semantic_search` | Meaning search over the built vectors (v1.2): ranks chunks by similarity and returns each publication's best section with a score. Needs a `[model]` endpoint and built vectors. | `query`, `k` (1-25, default 10) |
| `ask_vault` | Grounded question answering (v1.2): hybrid retrieval (vectors + keyword index) selects passages, the configured model answers from them only, cites `[pub_id]`, and lists the sources. Needs a `[model]` endpoint and built vectors. | `question`, `k` (1-12, default 6) |

Both v1.2 tools need vectors built once (`POST /api/build-embeddings` or TUI key 4). With no `[model]` endpoint configured they return the next step instead of guessing; keyword search never calls out.

## Client Configuration

<details open>
<summary><strong>Hermes</strong></summary>

```bash
hermes config set mcp_servers.fmv_local.url http://127.0.0.1:8420/mcp
```

</details>

<details>
<summary><strong>Claude Code</strong></summary>

```bash
claude mcp add --transport http fmv_local http://127.0.0.1:8420/mcp
```

</details>

<details>
<summary><strong>Claude Desktop, ChatGPT, Cursor, and anything else MCP-capable</strong></summary>

The URL is the whole configuration. Use it wherever your build accepts a streamable-HTTP server. Builds that only speak stdio need a bridge process (e.g. `mcp-remote`); the server is stateless, so a bridge needs no session handling. `GET /api/connect` on the daemon serves the current per-client snippets, and [`AI_APPS.md`](AI_APPS.md) carries the full guide, including the figure-delivery rules for AI apps.

</details>

<details>
<summary><strong>Direct HTTP (scripts, tests, other runtimes)</strong></summary>

The control API is plain HTTP on the same port: `GET /healthz`, `GET /api/status` (progress: `action.phase`/`done`/`total`/`message`), `POST /api/verify`, `POST /api/extract`, `POST /api/build-index`, `POST /api/build-embeddings` (202, or 409 while one action runs), `GET/PUT /api/config` (secrets masked), `GET /api/connect`, `GET /docs`.

Running the daemon on another box? The same snippets work with the daemon's host in the URL, plus the Authorization bearer header when a token is set. See [Run the daemon on a second machine](#run-the-daemon-on-a-second-machine).

</details>

## CLI reference

```text
vtrex serve           start the daemon: MCP + control API + /docs
                      (default 127.0.0.1:8420; config.toml [mcp])
vtrex tui             terminal management surface: browse, run the
                      verify/extract/build-index actions with live
                      progress, edit config
vtrex gui             egui window (cargo build --release --features gui)
vtrex status          readiness, read straight from GET /api/status
vtrex config get/set  settings round-trip; secrets never echoed
vtrex stop            stop a manually-run daemon (reads the pid file;
                      Linux/macOS)

vtrex verify | extract | build-index | install-service
                      placeholders for now ("not implemented"); those
                      actions run through the daemon (TUI or the control
                      API above)
```

## Architecture

<p align="center">
  <img src="assets/architecture.jpg" alt="vtrex architecture: corpus, daemon, surfaces" width="100%" />
</p>

1. **Corpus**: the Vault's Markdown subset: family zips under `MD/`, the `index.csv` catalog, the `SHA256SUMS` manifest, and the citation-map. The installer downloads it (direct zip or torrent subset) and verifies it against the manifest before anything is indexed.
2. **Daemon**: one binary: catalog load, sha256 verify gate (mismatched files are quarantined, never deleted), extraction to `md/`, SQLite FTS5 index build. Config and state live in `~/.local/share/fmv`; `config.toml` is the only precious file.
3. **Surfaces**: MCP over stateless streamable-HTTP (`/mcp`), the control API (`/api/*`), the Quickstart docs (`/docs`), the TUI, the feature-gated GUI, and `vtrex status`/`config` on the CLI.

## Data and privacy

Everything is local: corpus, index, and config live under `~/.local/share/fmv` on your machine. The server binds `127.0.0.1` by default, makes no external calls unless you configure a `[model]` endpoint, and collects nothing. Keyword search needs no model; v1.2 semantic search and ask call only the endpoint you set in `[model]`, and API keys set there are masked in every config read (`GET /api/config` shows a `<redacted>` sentinel that a whole-object `PUT` preserves). A remote bind is the one deliberate exception: it requires `mcp.auth_token`, answers only the hostnames listed in `mcp.allowed_hosts`, and every call carries that token. A family setup shares the one token; rotate it and every client updates at once.

## Limits

Honest list, because the gaps are part of the design:

- **Semantic search and ask need your own model endpoint** (v1.2). Keyword search (SQLite FTS5, porter tokenizer) stays the zero-setup default; `semantic_search`/`ask_vault` call only the endpoint you configure under `[model]`, over vectors built once (`POST /api/build-embeddings`, TUI key 4).
- **The Markdown corpus omits figures**; captions remain and the PDF links stay reachable. Figures are served by the companion ZIM tooling (`fmv_zim`, a separate project on Kiwix-format archives). See `AI_APPS.md` for how an agent delivers and annotates figures.
- **Glyph artifacts** in the source text (a `1` sometimes renders as `l` and vice versa). Query-side numeric expansion is on the list; results are never blanket-substituted ("platoon" has a legitimate `l`).
- **Linux `aarch64` binaries are not published** yet (x86_64 only).
- **macOS binaries are unsigned**: Gatekeeper will ask on first launch.
- **No Windows service installer yet**: run `vtrex serve` from your own session. A daemon started from a remote/SSH session ends with that session.
- **TOC is heading-based**, and the parity report records the divergences from upstream metadata (`docs/parity/divergence-report-2026-12-13.md`). The MD-quality audit is an n=1 sample; an extended cross-family spot check remains on the list.

## Corpus credit

Publications: T.REX ARMS Field Manual Vault (public-domain US military manuals, doctrine, and technical handbooks), retrieved from `files.trex-arms.com`. vtrex is an independent local tool; it is not affiliated with T.REX ARMS.

## License

No license has been chosen for this repository yet. Until a `LICENSE` file is added, GitHub's default applies (all rights reserved).
