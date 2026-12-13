# Glyph artifacts in the source text layers (documented limitation)

Status: v1 documented limitation. Not built: numeric-only query variant
expansion (v1.1 candidate, spec rev 4 §11/§14; rev-1 §7.4).

## What the artifact is

The audit of 2026-12-12 (`~/.hermes/plans/fmv-audit-evidence/README.md`)
traced it to the source, not to conversion: the PDF's own text layer
renders some digit `1` as lowercase `l`. The Phase row "1 & 3" is correct
in the rendered PDF, but `pdftotext` yields "l&3" — and the EPUB and the
Vault's Markdown files faithfully inherit it. Other source OCR quirks
("trespassingprovisioning", periods mid-lists) are present in the PDF
render itself.

Consequence for search: a publication's Markdown can contain `l` where
the printed manual has `1`, so a query typed from the printed page can
miss, and a query typed with the artifact can match text that looks
wrong.

## The policy (what vtrex does, and does not do)

1. **Never blanket l↔1 substitution.** "platoon" has a legitimate `l`;
   "FM 3-21.8" has a legitimate `1`. Any substitution table would corrupt
   real words and invent matches. Spec rev 4 §11 pins this: the v1.1
   candidate is numeric-only query variant expansion, and only for purely
   numeric/short queries — never a blanket swap.
2. **Never "fix" corpus text.** The mirror is read-only (spec §12); the
   tools return the source text byte-for-byte. `read_publication`'s
   frame is the file's content with CRLF normalized to LF — no character
   is rewritten, inserted, or dropped.
3. **The artifact form is searchable in its own shape.** FTS5 with the
   porter/unicode61 tokenizer indexes "l&3" as the tokens `l` `3`, so a
   query for `l&3` (or the phrase `"l&3"`) finds it. A clean "1 & 3"
   query does not match the artifact text — that is the limitation, and
   it is honest: the tools never pretend the digit is there.

## What to do when a search misses because of the artifact

- Search a nearby distinctive word instead (the sentence around the
  artifact usually has plenty).
- Search the artifact form itself (`l&3`, `platoo n`-style readings) when
  you know the text layer mangled it.
- `get_publication`'s heading TOC and `read_publication`'s word mode both
  read the same unaltered text — word mode's phrase matching is literal,
  so it inherits the same limitation and the same honesty.

## Where the policy is enforced

`src/mcp_tools.rs` tests pin it down (synthetic fixtures only, offline):

- `glyph_lookalikes_are_never_conflated_in_either_direction` — a
  digit-substituted query ("plat10on") never reaches the legitimate word
  ("platoon"); the artifact form matches only in its own shape.
- `read_publication_never_rewrites_corpus_text` — the frame contains the
  source bytes verbatim ("platoon", "l&3" intact; no substituted
  variants).
- `match_builder_keeps_lookalikes_and_drops_punctuation_words` — the
  FTS5 expression builder neither folds glyph lookalikes nor emits empty
  phrases for punctuation-only words.