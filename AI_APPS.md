# AI_APPS.md — using vtrex (and the ZIM companion) from any AI app

> **For humans:** this file is meant to be handed to an AI app. Paste it into
> Claude Code's `CLAUDE.md`, Claude/Desktop project instructions, ChatGPT
> custom instructions, a Cursor rules file — or keep it at the repo root so an
> agent working in the checkout finds it. It tells the AI what MCP servers are
> available, how to connect, and the rules for showing and altering manual
> figures — the same workflow Hermes uses.

You have (or can be pointed at) two local MCP servers. Both speak MCP over
stateless streamable HTTP. No session IDs. A loopback bind needs no auth;
any non-loopback bind requires the token (`mcp.auth_token`): the daemon
refuses to start on a non-loopback bind without one, and every `/mcp` and
`/api/*` call then carries `Authorization: Bearer <token>` (`/healthz`
stays open).

| Server | Key | What it serves | Default URL |
|---|---|---|---|
| **vtrex** | `fmv_local` | Keyword search + reading over 6,472 public-domain US military field manuals (Markdown subset — figures omitted, captions kept) | `http://127.0.0.1:8420/mcp` |
| **zimtool** (optional companion) | `fmv_zim` | The Kiwix ZIM edition: same corpus **plus ~411k figures**, with annotation and emphasis tools | `http://<your-zimtool-host>:8471/mcp` |

The canonical, always-current per-client connection snippets live at
`GET /api/connect` on the vtrex daemon (Hermes / Claude / ChatGPT / Grok /
generic). When in doubt, fetch that.

## Connecting

**Claude Code**
```bash
claude mcp add --transport http fmv_local http://127.0.0.1:8420/mcp
```
or in `.mcp.json`:
```json
{ "mcpServers": { "fmv_local": { "type": "http", "url": "http://127.0.0.1:8420/mcp" } } }
```

**Claude Desktop / ChatGPT / any app with an MCP server setting** — paste the
URL above wherever your build accepts streamable-HTTP servers. Builds that only
speak stdio need a bridge proxy (e.g. `mcp-remote`); the servers are stateless,
so a bridge needs no session handling. ChatGPT's MCP support varies by build
and plan — check its current server settings rather than assuming.

**Hermes**
```bash
hermes config set mcp_servers.fmv_local.url http://127.0.0.1:8420/mcp
```

**Generic / Cursor / OpenCode / anything else** — the URL is the whole
configuration.

### Remote endpoint (daemon on another machine)

When the daemon binds a non-loopback address, the base URL points at the
daemon host and the calls carry headers. Apps that accept per-server
headers take the remote form directly:

```json
{ "mcpServers": { "fmv_local": { "type": "http", "url": "http://DAEMON-HOST:8420/mcp",
  "headers": { "Authorization": "Bearer THE-PASSWORD" } } } }
```

The daemon machine needs `mcp.allowed_hosts` (config.toml) to list the
Host your client sends, or the listener answers 403. Bare hostnames are
fine; ports are ignored when matching. A non-loopback bind requires the
token: the daemon refuses to start without one.

**Claude Code** can send the Host header itself, so the allowlist can
stay loopback (the listener accepts `localhost`, `127.0.0.1`, `::1`
with any port; the host part is what matters):

```bash
claude mcp add --transport http fmv_local http://DAEMON-HOST:8420/mcp \
  --header "Host: localhost:8420" \
  --header "Authorization: Bearer THE-PASSWORD"
```

Clients that cannot override Host (Docker-network setups, observed with
Open WebUI) need a small reverse proxy with a Host rewrite on the daemon
machine; nginx and caddy both work, and the caddy snippet in the README
is the canonical form.

Debugging note: some clients surface the 403 Host rejection as a generic
"Needs authentication" error. If auth seems to fail while no token is
configured, suspect the Host header first. And keep the framing straight:
the Host relabel is not access control; the token is.

### Family recipe: one shared password

For household use, one password covers everyone.

1. Generate a password: `openssl rand -base64 24` (or any strong
   generator).
2. Set it on the daemon machine: `vtrex config set mcp.auth_token
   "THE-PASSWORD"`. This is the family password; the same value is what
   every family client sends as the Authorization bearer header.
3. List the names family devices will use in `mcp.allowed_hosts`
   (config.toml; bare hostnames are fine, ports are ignored when
   matching).
4. Set the bind to `0.0.0.0` or the LAN IP (`vtrex config set mcp.bind
   "0.0.0.0"`). The daemon refuses to start on a non-loopback bind
   without a token, so the config cannot silently go wrong.
5. Family clients add the header `Authorization: Bearer THE-PASSWORD`
   in their normal header field.

Trust note: anyone with the password can read the vault and run control
actions. Treat it as a household secret and rotate it by re-running the
config set command. The daemon stores the token in its own config file
at mode 0600 and never prints it (`vtrex config get` masks it as
`<set>`).

## Tools

**vtrex (`fmv_local`)** — same four tools and field names as the upstream
T.REX ARMS vault: `search_vault`, `get_publication`, `read_publication`,
`get_citations`. v1.1 adds two local tools after them: `semantic_search`
(meaning search over built vectors) and `ask_vault` (grounded answers that
cite `[pub_id]` and list sources). Both need the operator-configured
`[model]` endpoint and built vectors (`POST /api/build-embeddings` or TUI
key 4); unconfigured, they return the next step instead of guessing.

Prefer `search_vault` for exact keyword work, filters, and browse; prefer
`semantic_search` when you want ranked passages to read yourself; prefer
`ask_vault` when the user asks a question the manuals answer and you want
a cited, grounded answer.

**zimtool (`fmv_zim`)** — `zim_search`, `zim_get_article`, `zim_list`,
`zim_about`, plus the two figure tools below.

## Figure rules — read this before showing or altering an image

1. **Figures live in the ZIM world.** vtrex's Markdown omits figures and keeps
   their captions (the PDF links in metadata stay reachable). For "show me the
   figure/diagram," go through zimtool.
2. **Getting images:** `zim_get_article` returns `images[]` (served URLs),
   `base_url`, and an `image_delivery` hint; `zim_get_image` fetches one
   resource and returns a ready `deploy` command.
3. **Chat clients cannot render private/tailnet image URLs inline** — SSRF
   guards block them by design. To display a figure you fetched by URL:
   download it to a local file, then attach that file (Hermes:
   `MEDIA:<absolute-path>`; other apps: their file/attachment mechanism).
4. **Circle / point / label → `zim_annotate`.** Use your own vision to pick
   the region in normalized 0–1 coordinates; the server draws
   circle/arrow/box/text **on top of the original pixels** (nothing is
   regenerated) and returns an MCP image content block that renders inline in
   most apps. This is the primary path for "exactly what the user asked
   about" — it is deterministic and pixel-exact.
5. **Semantic emphasis → `zim_emphasize`** (local InstructPix2Pix; modest
   quality, tens of seconds per edit) **or your platform's image-editing
   model** (e.g. Gemini image models, `gpt-image-1`). Use it for "highlight
   the worn surface"-style asks. **Never default to regenerating a reference
   figure** — the overlay in rule 4 preserves the original; generation does
   not.
6. **Cite by publication id + edition + chapter path** (e.g.
   `fm_3-22-37_2003-01`, ch005) and name the source: T.REX ARMS Field Manual
   Vault.

## Corpus quirks that will affect your answers

- **Glyph artifacts:** the source text renders some `1`s as `l` and vice
  versa. If a query typed from a printed page misses, try digit/letter
  variants — but never blanket-substitute `l`↔`1` in results ("platoon" has a
  legitimate `l`).
- **Keyword search needs no model** (SQLite FTS5, porter tokenizer, millisecond
  queries). v1.1 semantic search and cited answers (`semantic_search`,
  `ask_vault`) run on the operator-configured `[model]` endpoint over built
  vectors; ask answers cite `[pub_id]` and list sources.
- **TOC is heading-based** (no page numbers); the `function` filter is
  best-effort, mapped onto family/group.
- **Single-writer daemon:** verify/extract/build-index actions run one at a
  time (a second one gets HTTP 409 while busy). Reads are always available.

## Example flows

**Text question:** `search_vault("javelin trigger group")` →
`get_publication` → `read_publication` for the chapter → answer, citing
pub-id + edition.

**Figure request:** `zim_search("javelin launcher")` → `zim_get_article` →
pick the figure → `zim_annotate(path, marks=[{"mark":"circle","x":0.42,
"y":0.31,"w":0.2,"h":0.25,"text":"trigger group"}])` → attach the returned
image. Fallback when a platform can't render image blocks: `zim_get_image` →
curl the URL to a local file → attach the file.

**Emphasis request:** try the `zim_annotate` overlay first (exact, instant);
escalate to `zim_emphasize(path, instruction="highlight the wear pattern")`
only when the ask needs something geometry cannot draw.