# vtrex docs

## Quickstart

Where to start, highest impact first: the download. Open the T.REX torrent in whatever client you already use, deselect `PDF/` and `EPUB/`, and let it pull the three things vtrex actually needs: `MD/`, `citation-map/`, and `index.csv`. That subset is 1.5 to 3 GB of a 108 GB torrent, and it comes down in the background while you do everything else. (The weight lives in the PDFs, and the text is already converted; pulling all 108 GB to re-read a text layer you already hold is a purchase, not a setup.)

Install vtrex while that runs. Linux gets the .deb package or the one-line install script; Windows and macOS get a portable binary. Either way, vtrex installs itself as a background service that starts with your machine and stays out of your way. (It asks whether you want the graphical panel or the text one, but only if it can tell you have a screen to put one on.)

Point vtrex at the download folder and run its one action, which verifies, unpacks, and indexes everything in a single pass. Progress shows live, and when something is not ready the panel names the single next thing to do. (The verify step checks every file against the list that shipped with the torrent, so a corrupted manual gets quarantined instead of quietly reaching your assistant.)

Connect your AI assistant. Assistants reach local tools through a standard called MCP, and vtrex speaks it at one address:

```
http://127.0.0.1:8420/mcp
```

Paste that address into whatever assistant you use; for Hermes, the one line is:

```
hermes config set mcp_servers.fmv_local.url http://127.0.0.1:8420/mcp
```

Search. Keyword search works the day you install it, in milliseconds, across about 6,500 manuals. (Meaning-based search and grounded answers ship in v1.2, on a model endpoint you configure yourself; keyword search needs none of that.)

That is the whole procedure: one long download, one install, one verify action, one address, one search. Everything below assumes you want the long version.

## If you'd rather your AI assistant know how it works, and would rather not be bothered

The Quickstart is the short path; this section is the long one. What the daemon is, how each piece works, where the corpus comes from, and what the mirror honestly is not.

### What this is

vtrex turns the T.REX ARMS Field Manual Vault into a local corpus your AI assistant can search. The vault is a 108 GB torrent of military field manuals; vtrex indexes the Markdown subset, verifies every file against the torrent's own checksum manifest, and serves the result over MCP to whatever client you point at it. It downloads nothing, converts nothing, and keeps every byte of corpus data on your disk. (One daemon, one config file, one folder of Markdown: the failure modes are few, and the fix for most of them is "run verify again.")

The four upstream tools cross the wire: `search_vault`, `get_publication`, `read_publication`, and `get_citations`, with the same field names the upstream vault uses, and v1.2 adds two local tools after them: `semantic_search` and `ask_vault`. The daemon runs under systemd, restarts on failure, and the control API plus docs stay reachable over tailnet when you want them off-box: a remote bind lists its hostnames in `mcp.allowed_hosts` and requires `mcp.auth_token`, and the daemon refuses to start on a non-loopback bind without the token. (Headless is not a degraded mode here; it is the default mode. The GUI is a guest.)

### Installing

Two ways in, and both detect before they ask. On Linux there is the .deb package and the one-line install script; either drops the binary and the systemd unit, starts the daemon, and probes for a graphical environment. A display present means you get asked "GUI or TUI management?" and the answer lands in config.toml; a headless box skips the ask (a GUI would have nothing to draw on), defaults to TUI or CLI, and says so in writing instead of leaving you to find out. (Detect-then-ask, not detect-and-assume: the preference is recorded, re-runnable later with `vtrex config set management ...`, and overridable per invocation.)

Windows and macOS ship portable static binaries for v1, and packaged installers (.msi, .dmg, homebrew) are a fast-follow. A display always exists there, so the GUI is the default surface and TUI plus CLI stay available. (The daemon runs headless on every platform either way; detection only picks the management surface.)

### Getting the manuals

The app downloads nothing, so the torrent client does the fetching, and the steps are the whole strategy. Open the T.REX torrent in whatever client you already use (qBittorrent, Transmission, Deluge, BiglyBT all carry per-file selection), deselect `PDF/` and `EPUB/`, and let it pull `MD/`, `citation-map/`, and `index.csv`, the Markdown subset plus its manifest, which together run about 1.5 to 3 GB of the 108 GB torrent.

Why not the whole thing? The weight lives in the PDFs, and the text is already converted: the Markdown is the manuals, minus the page furniture a homelab has no use for. Six thousand-odd PDFs is a storage plan; a few gigabytes of Markdown is a Tuesday. (I am not above saying it plainly: downloading 108 GB to re-read a text layer you already hold is a purchase, not a setup.)

One thing so nobody hunts for it: there is no magic MD-only torrent. A purpose-built torrent would not help, because piece hashes depend on file layout, so a rebuilt torrent cannot reuse the original swarm's pieces. Client-side deselection is the answer, and every mainstream client already has it. (A magic torrent would be nice. The piece math says no.)

Refresh works the same way: re-download with your client (piece-level delta is the client's job), then re-verify and re-index. For disk planning: the MD subset is 1.5 to 3 GB, the fts5 index vtrex builds afterward lands around 1 to 3 GB more, and the catalog (~6,500 rows) sits in RAM at tens of megabytes.

### Verifying and indexing

One action. Point vtrex at your download folder and it verifies, extracts, and builds the keyword index in a single pass, with live progress and a readiness panel that names the single next action whenever something is not ready. (The CLI shape is `vtrex config set corpus_path ...` followed by the one-shot `vtrex verify`, `vtrex extract`, and `vtrex build-index`; the TUI carries the same operations as triggers, and every surface shows live progress.)

The verify gate deserves the plain explanation. Every .md file is checked with sha256 against `index.csv`, the torrent's own manifest; a mismatch quarantines the file, marks the corpus NOT-READY, and lists the offending ids. vtrex never serves partial data silently. (A quiet checksum failure is how you end up citing a manual with a missing chapter, so the gate fails loud on purpose.)

The keyword index is SQLite FTS5 with a porter tokenizer: millisecond queries across the corpus, built once after extract, rebuilt on refresh. A mass-removal guard holds and warns when more than 5% or more than 25 publications go missing, because a third of the corpus gone in one mis-clicked torrent is an incident, not a sync, and the guard treats it that way.

### Connecting your AI

The daemon speaks MCP over stateless streamable-HTTP at POST /mcp, with the same four tools the upstream vault exposes plus two v1.2 additions (`semantic_search`, `ask_vault`), and the default address is the one your client wants on day one (a tailnet bind changes the host, not the shape: the host goes into `mcp.allowed_hosts` and the token rides the Authorization header):

```
http://127.0.0.1:8420/mcp
```

Any MCP client that speaks streamable-HTTP takes that URL. For Hermes, the one-liner:

```
hermes config set mcp_servers.fmv_local.url http://127.0.0.1:8420/mcp
```

Claude, ChatGPT developer mode, and Grok all accept MCP server configuration; paste the same URL into whichever one you use. (Bearer enforcement is live: with `mcp.auth_token` set, every `/mcp` and `/api/*` call needs `Authorization: Bearer <token>`, and a non-loopback bind refuses to start without it. Loopback keeps the no-auth shape, `/healthz` stays open in every configuration, and WAN exposure still wants TLS in front.)

### Searching and asking

Keyword search works the day you install it. FTS5 gives you millisecond full-text across ~6,500 manuals with phrase queries and family filters, and the four upstream MCP tools return the same fields as upstream, spot-checked document by document against the live vault by the parity harness. (Keyword parity came first because it is the bar semantic search has to clear before it ships; modesty had nothing to do with it.)

Semantic search and grounded answers ship in v1.2, on top of your own model endpoint. Point `[model]` at any OpenAI-compatible server (Ollama, llama.cpp, or a full chat model), let the dimensions auto-detect or set them by hand, and build vectors once from the TUI (key 4) or `POST /api/build-embeddings`. `semantic_search` ranks chunks by meaning; `ask_vault` answers from the retrieved passages only, cites each source as `[pub_id]`, and lists the sources at the end. With no endpoint configured, both tools return the next step to run instead of guessing. (Yes, a full chat model is a supported configuration; "even if it is a full llm model" is the spec's phrasing, and it is honored.)

Field notes from the first live run (2026-12-15): 40 pubs out of the Vault ZIM (a declassified CIA memorandum, Army doctrine, a 60-chapter CMH logistics study, and the rest), extracted by `scripts/extract_zim_corpus.py`, verified, indexed, and embedded on an office box. The endpoint was Ollama on a Quadro P2000: nomic-embed-text for vectors at batch 128, llama3.2:3b for answers. The build took 18.3 min end to end for 13,799 chunks, about 21 chunks/s of embedding, and an 18 MB keyword index; verify itself was 80 ms for 40/40. `scripts/live_semantic_battery.py` then drove the surface. All ten semantic queries ranked the expected pub first, paraphrases included, at roughly 180 ms each. The Sources footer stayed correct on every ask, and the out-of-corpus question got a plain not-covered reply instead of a guess. `scripts/live_grounding_check.py` cross-checked every answer against the raw ZIM article text: six of eight answers were grounded, one leaked a definition the model knew from training rather than the passages (it also claimed the memorandum was not there), and one at k=12 drifted into offering to summarize. Two lessons for operators. Small chat models follow the [pub_id] protocol inconsistently and degrade at high k; a bigger endpoint fixes both. And a section-specific question can retrieve a table-of-contents chunk ahead of the substance, because front matter is keyword-dense; chunk-quality auditing stays on the list. The full 6,471-pub corpus came in at 2,117,379 chunks, and its build started on 2026-12-15 on this same card: 23.5 chunks/s, about 25 hours, resumable. The numbers are in the log, and the log is honest.

Ask mode went live in v1.2 (2026-12-15). The full index is a one-time background build, and its cost is the hardware you run it on, for the 2,117,379 chunks the 2026-11 ZIM yields. On the measured rig, a Quadro P2000 (a 2016 workstation GPU) running Ollama, it is about 25 hours at 23.5 chunks/s. Scale by memory bandwidth: a modern mid-range GPU (RTX 3060 class, roughly 3.7x) lands at 6-9 hours, and a modern high-end card (RTX 4090 class) at 1-3 hours. The low end is the prepper case: a 2012-era laptop, 2 cores, CPU only, open firmware and replaceable parts, a small local model for answers. There the full index is 1-3 months of continuous runtime, and that is workable, because the build resumes, so nightly batches spread it over a few months, indexing one family at a time works, and the 40-pub verification slice alone is a couple of days there. Asking costs a fraction of indexing on the same hardware: 10-20 seconds per answer from a 3B model on the P2000, tens of seconds to a minute on the old laptop, milliseconds for keyword search anywhere. Index what you need, when you can; search while it runs.

A pre-built index is planned for a future release: built from the official corpus with the default model, one per vault version, hash-pinned like the corpus download. It has to come from the official corpus, not a private conversion, because every vector binds to its chunk text by content hash; an index whose chunks do not match the deployed corpus is discarded on first sync. Until that route exists, the build above is the way.

### Honest limits

The mirror is honest about what it is not. Figures and diagrams are omitted from the Markdown and their captions are kept, so a caption tells you what you are missing, and the PDF links in the metadata stay reachable, pointing at the public T.REX files, because a caption pointing at nothing helps no one. The source text layers carry glyph artifacts inherited from the PDFs, most visibly a digit 1 that renders as a lowercase l in some passages (1→l in its starkest form), so a query typed from the printed page can miss; vtrex never blanket-swaps l and 1, because "platoon" has a legitimate l, and the next candidate is numeric-only query expansion.

Two more limits, stated plainly. The Markdown derives from the EPUB edition of each manual, so the mirror inherits that edition's text rather than re-converting the PDFs. And the conversion audit behind the mirror is an n=1 sample: one manual, NAVEDTRA 14027, traced end to end, with an extended cross-family spot check pending. (I would rather state that caveat here than bury it in a changelog, because you should not have to read code to learn what your mirror is not.) Until that check lands, treat the mirror's edges as load-bearing: the table of contents is heading-based because the Markdown carries no page markers, page counts are not carried, and the `function` filter is best-effort, mapped onto family/group where the upstream taxonomy has no local column.