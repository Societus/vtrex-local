# Additive tools (v1.2) — divergence class, not a failure

The v1.2 semantic mode adds two local-only tools after the four frozen
upstream entries: `semantic_search` and `ask_vault`.

- `upstream-tools-rev1.json` is unchanged. The four upstream tools are
  still served first, in the same order, field-for-field identical
  (title, description, inputSchema, annotations, outputSchema).
- The parity harness records the longer local list as a DIVERGENCE with
  the note "additive tools; upstream four untouched", never a MISMATCH:
  the fixture entries must be a same-order prefix of the served list.
- An extra tool in the wrong position, or a missing upstream entry, is
  still a MISMATCH and fails the run.
- Both additions need the operator-configured `[model]` endpoint and
  built vectors (`POST /api/build-embeddings` or TUI key 4). Unconfigured,
  the tools return the next step to run instead of guessing; keyword
  search never calls out.
- Source lines in both tools carry the publication id and no public
  vault URLs (added 2026-12-15 after a field report: clients quoted the
  URLs instead of the local copy). The id is the offline locator —
  `read_publication` with the id. The four upstream tools keep their
  Vault page and PDF/EPUB links (frozen), and the server instructions
  tell clients those URLs are informational and need internet.