# ADR 0001 — MCP SDK choice: `rmcp` (the official Rust SDK), pinned ≥1.4.0

- **Date**: 2026-12-12
- **Status**: Accepted
- **Deciders**: vtrex-local chain (card C1 / M0b spike)
- **Context**: spec rev 4 §6 ("Rust MCP SDK: `rmcp` (pin ≥1.4.0 …) or the official
  `modelcontextprotocol/rust-sdk`. Decide at M0.") and card C1's dependency
  allowlist. The daemon must serve an MCP server over stateless
  streamable-HTTP (`POST /mcp`, JSON-RPC 2.0) with the four upstream tool
  schemas verbatim, plus `GET /healthz`.

## Findings (all verified live 2026-12-12 against primary sources)

### 1. The allowlist's two options are the same artifact

crates.io metadata for `rmcp` lists `repository` and `homepage` =
`https://github.com/modelcontextprotocol/rust-sdk/`, and that repository's
README opens: "RMCP — An official Rust Model Context Protocol SDK
implementation with tokio async runtime." The crate *is* the official SDK;
there is no second, separate "rust-sdk" crate to choose. The C1 allowlist
dichotomy ("rmcp ≥1.4.0 … or modelcontextprotocol/rust-sdk") therefore
collapses to a single candidate. This is a spec-allowlist observation, not a
silent reinterpretation: the allowlisted option "rmcp" is unambiguously the
official SDK.

### 2. RUSTSEC-2026-0189 is real, affects `rmcp` <1.4.0, and is fixed in 1.4.0

Verified from the RustSec advisory-db (primary source;
`crates/rmcp/RUSTSEC-2026-0189.md` — note the rustsec.org web JSON endpoint
returned 404 while the advisory-db raw file is authoritative):

- **Advisory**: DNS rebinding vulnerability in the rmcp Streamable HTTP
  server transport. Prior to 1.4.0 the transport did not validate the
  incoming `Host` header, so a malicious public website could (via DNS
  rebinding) enumerate and invoke tools of a loopback/private-network MCP
  server. CVSS 3.1 `AV:N/AC:L/PR:N/UI:R/S:U/C:H/I:H/A:H`.
- **Aliases**: CVE-2026-42559, GHSA-89vp-x53w-74fx, GHSA-fvh2-gm75-j4j7.
  (GHSA-fvh2-gm75-j4j7 is cross-listed with a same-family DNS-rebinding
  advisory for the unrelated `dynoxide` crate, patched there in 0.9.13;
  RUSTSEC-2026-0140 is listed as related. Neither changes this decision.)
- **Patch**: `patched = [">= 1.4.0"]`. rmcp 1.4.0 (2026-04-09) added host
  check (PR #764, CHANGELOG "*(http)* add host check") with a default
  loopback-only `Host` allowlist returning HTTP 403 on mismatch.
- **Current state**: crates.io max/default version **3.13.0** (published
  2026-12-09; 77 versions since 0.1.x in 2025-03; steady monthly cadence
  through 2026: 1.4.0 Apr → 3.13.0 Dec). Any current release satisfies the
  ≥1.4.0 floor.

### 3. Stateless streamable-HTTP is first-class in rmcp 3.x

From the rmcp 3.13.0 source (crate tarball, crates.io):

- `transport::streamable_http_server::StreamableHttpService` is a
  `tower_service::Service<Request<Body>>` — mountable on any HTTP server
  that speaks tower; `StreamableHttpServerConfig` exposes
  `legacy_session_mode`, `json_response`, `allowed_hosts`, `allowed_origins`,
  SSE keep-alive, cancellation, and body-size limits.
- `legacy_session_mode(false)` = the server creates no sessions. Per
  SEP-2567, protocol versions ≥2026-07-28 are *always* served statelessly
  regardless of the flag. A `NeverSessionManager` also exists. The SDK's own
  test suite (`tests/test_stateless_http_server_requests.rs`,
  `tests/test_stateless_protocol_version.rs`) exercises the stateless path.
- `allowed_hosts` defaults to `["localhost", "127.0.0.1", "::1"]` — the 1.4.0
  DNS-rebinding fix. For this daemon's loopback default bind we keep the
  default untouched (never `disable_allowed_hosts()`); a tailnet bind in a
  later card must add the tailnet hostnames to the allowlist explicitly.
- Protocol range: implements MCP `2026-07-28`, compatible with `2025-11-25`
  and earlier (repo README). Upstream vault.trex-arms.com negotiates
  `2025-06-18` (captured in `docs/parity/upstream-initialize-rev1.json`);
  rmcp supports that version's handshake, so parity clients work.
- License: MIT → Apache-2.0 transition in progress (repo LICENSE: new code
  Apache-2.0). Toolchain: CHANGELOG records Rust 1.92 as of 1.4.0; local
  toolchain is rustc 1.94.1.

### 4. Canonical wiring needs three direct dependencies

rmcp is async-only (tokio). Serving its tower service over HTTP canonically
uses axum — this is exactly how the SDK's own tests wire the stateless
server (`axum::Router::new().route_service("/mcp", service)` + `axum::serve`).
Direct dependencies beyond the literal card allowlist, flagged for
coordinator approval in the C1 card comment (constraint 2):

| Crate | Why | Supply-chain delta |
|---|---|---|
| `tokio` | mandatory async runtime for rmcp | none — already an unconditional rmcp dep |
| `axum` 0.8 (`default-features=false, features=["http1","tokio"]`) | HTTP serving glue for the tower service, per SDK's own tests | the only new crate in our tree |
| `serde_json` | parse the committed verbatim schema fixture into `rmcp::model::JsonObject` | none — already an rmcp dep |

## Decision

**Use `rmcp` (the official Rust MCP SDK), pinned `version = "3"`** (3.13.0
at time of writing; satisfies the ≥1.4.0 advisory floor with margin), with
features `server` + `transport-streamable-http-server`. Config rules for
this daemon:

1. `legacy_session_mode(false)` — stateless; never require or issue
   `Mcp-Session-Id` (matches upstream behavior verified 2026-12-12 and
   card step 4).
2. Keep the default loopback `allowed_hosts`; never disable host validation.
3. `serverInfo.name` = `"vtrex-local"` (card C1 step 3; upstream's
   "T.Rex Arms Field Manual Vault" and rev-1's "fmv-mcp-local" are
   superseded by the operator-confirmed rename).
4. Tool schemas served verbatim from `docs/parity/upstream-tools-rev1.json`
   (built as `rmcp::model::Tool` values with the fixture's `inputSchema`
   passed through as raw `JsonObject` — no schemars regeneration, which
   could not guarantee byte-faithful field names/structure).

## Alternatives considered

- **"Official modelcontextprotocol/rust-sdk" as a separate choice** — not a
  real alternative; same artifact (finding 1).
- **Hand-rolled JSON-RPC 2.0 over tokio/hyper** — rejected: re-implements
  protocol negotiation, SSE framing, and error taxonomy the SDK already
  solves; parity and security-audit burden without allowlist benefit.
- **`modelcontextprotocol/go-sdk`** — out of scope: rev 4 locked the Rust
  implementation; the Go spec is superseded.
- **Pinning older (e.g. 1.4.0 exactly)** — rejected: no security reason to
  sit below current; 3.x is the maintained line and the stateless behavior
  is cleanest there. Cargo.lock pins the exact resolution for reproducibility.

## Consequences

- Positive: official, actively maintained SDK; stateless streamable-HTTP is
  a tested first-class mode; the DNS-rebinding fix is included; schema
  pass-through keeps the parity fixture authoritative.
- Accepted costs: async runtime required (tokio); axum enters the tree;
  3.x is a young major (a migration guide exists for 2→3, so future majors
  are handled deliberately); `cargo update` churn tracked via Cargo.lock.
- Follow-ups for later cards: tailnet bind must extend `allowed_hosts`;
  real tool implementations replace the C1 stubs (M2).