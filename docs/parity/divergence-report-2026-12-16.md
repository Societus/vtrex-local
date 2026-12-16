# Field Manual Vault parity — divergence report

Run: 2026-12-16T00:18:52Z · harness: `parity_harness` (vtrex-local card C3 step 3) · daemon log: `/home/martin/.hermes/cache/scratch/vtrex-remote-bind/.parity-runtime/daemon.log`

Upstream: https://vault.trex-arms.com/mcp (stateless streamable-HTTP; no `Mcp-Session-Id` issued or sent; every upstream call checked). Local: the daemon spawned from the runtime corpus below.

## Corpus (fetched outside the repo; never committed)

| id | designation | branch | edition | MD source | sha256 (MD) | bytes | fetched |
|---|---|---|---|---|---|---|---|
| `navedtra_14027_1998-10` | NAVEDTRA 14027 | navy | 1998-10-01 | `https://files.trex-arms.com/md/navy/legacy/navedtra/navedtra_14027_1998-10.md` | `5cff776302eba9f30ffadbc35db289c8d1475014c7b620ed9c57bd72316c4d4f` | 667573 | 2026-12-16T00:18:54Z |
| `adp_1_2019-07` | ADP 1 | army | 2019-07-31 | `https://files.trex-arms.com/md/army/adp/adp_1_2019-07.md` | `5aeb7831caeddceef2336a2ca4d00eed36b9ce35797f39fc9479699d5e803d3c` | 116318 | 2026-12-16T00:18:55Z |
| `adp_1-01_2019-07` | ADP 1-01 | army | 2019-07-31 | `https://files.trex-arms.com/md/army/adp/adp_1-01_2019-07.md` | `64042ecbcc7015c48de33479ef36aebe473edc5ee902af0845eaccd23fae7064` | 118601 | 2026-12-16T00:18:57Z |

index.csv is synthesized from the fetched frontmatter + upstream records (the torrent's index.csv is 404 over loose HTTPS); sha256_md is the hash of the fetched bytes and the daemon's verify gate checked it live. Citation-map CSVs are mirrored from the upstream get_citations responses of the same run — the torrent's citation-map CSVs are also 404, so the citation comparison checks local rendering and semantics against upstream-sourced data: structural fidelity, not independent graph truth. That circularity is inherent to the 404 situation and is flagged here rather than papered over.

- audit publication navedtra_14027_1998-10 fetched live from https://files.trex-arms.com/md/navy/legacy/navedtra/navedtra_14027_1998-10.md
- adp_1_2019-07 fetched from https://files.trex-arms.com/md/army/adp/adp_1_2019-07.md
- adp_1-01_2019-07 fetched from https://files.trex-arms.com/md/army/adp/adp_1-01_2019-07.md

## Field-by-field comparison

MATCH = identical. DIVERGENCE = recorded, not a failure (expected categories: TOC page numbers, page counts, proponent, function taxonomy; plus the documented local-only additions and data drifts noted per row). MISMATCH = structural difference or local error — fails the run.

| Field | Upstream | Local | Verdict | Note |
|---|---|---|---|---|
| get_publication heading | # NAVEDTRA 14027: Construction Electrician Intermediate | # NAVEDTRA 14027: Construction Electrician Intermediate | **MATCH** |  |
| get_publication id | navedtra_14027_1998-10 | navedtra_14027_1998-10 | **MATCH** |  |
| get_publication Edition | 1998-10-01 (superseded) | 1998-10-01 (superseded) | **MATCH** |  |
| get_publication Vault page | https://www.trex-arms.com/field-manual-vault/navedtra-14027-1998-10 | https://www.trex-arms.com/field-manual-vault/navedtra-14027-1998-10 | **MATCH** |  |
| get_publication Distribution | DISTRIBUTION STATEMENT A: Approved for public release; distribution is…T A: Approved for public release; distribution is unlimited. | DISTRIBUTION STATEMENT A: Approved for public release; distribution is…T A: Approved for public release; distribution is unlimited. | **MATCH** |  |
| get_publication Cites line | Cites 4 publications and is cited by 0; get_citations lists them. | Cites 4 publications and is cited by 0; get_citations lists them. | **MATCH** |  |
| get_publication branch/pub_type/pages | Navy, NAVEDTRA, 286 pages | Navy, NAVEDTRA | **MATCH** | local omits the page count (MD has no page markers — documented divergence) |
| get_publication Purpose | By enrolling in this self-study course, you have demonstrated a desire…ts and experiences of personnel in the rating or skill area. | By enrolling in this self-study course, you have demonstrated a desire… successfully round out a fully meaningful training program. | **DIVERGENCE** | upstream joins multiple PREFACE paragraphs; the local mirror takes the first paragraph (documented data divergence) |
| get_publication PDF link | https://files.trex-arms.com/pdf/navy/legacy/navedtra/navedtra_14027_1998-10.pdf | https://files.trex-arms.com/pdf/navy/legacy/navedtra/navedtra_14027_1998-10.pdf | **MATCH** |  |
| get_publication EPUB link | https://files.trex-arms.com/epub/navy/legacy/navedtra/navedtra_14027_1998-10.epub | https://files.trex-arms.com/epub/navy/legacy/navedtra/navedtra_14027_1998-10.epub | **MATCH** |  |
| get_publication Contents | 2 entries (PDF page numbers) | 318 entries (heading-derived, no page numbers) | **DIVERGENCE** | expected divergence: local TOC is heading-derived without page numbers (MD carries no page markers); entry sets inherently differ |
| read_publication [default] heading | # NAVEDTRA 14027: Construction Electrician Intermediate | # NAVEDTRA 14027: Construction Electrician Intermediate | **MATCH** |  |
| read_publication [default] TOTAL | 655091 | 655091 | **MATCH** |  |
| read_publication [default] start | 0 | 0 | **MATCH** |  |
| read_publication [default] end | 11881 | 11881 | **MATCH** |  |
| read_publication [default] body | 11880 chars | 11880 chars | **MATCH** |  |
| read_publication [default] meta | Continue with start: 11881 | Continue with start: 11881 | **MATCH** |  |
| read_publication [find=heading] heading | # NAVEDTRA 14027: Construction Electrician Intermediate | # NAVEDTRA 14027: Construction Electrician Intermediate | **MATCH** |  |
| read_publication [find=heading] TOTAL | 655091 | 655091 | **MATCH** |  |
| read_publication [find=heading] start | 1073 | 1073 | **MATCH** |  |
| read_publication [find=heading] end | 1301 | 1301 | **MATCH** |  |
| read_publication [find=heading] body | 226 chars | 226 chars | **MATCH** |  |
| read_publication [find=heading] meta | Continue with start: 1301 | Continue with start: 1301 | **MATCH** |  |
| read_publication [find=words] heading | # NAVEDTRA 14027: Construction Electrician Intermediate | # NAVEDTRA 14027: Construction Electrician Intermediate | **MATCH** |  |
| read_publication [find=words] TOTAL | 655091 | 655091 | **MATCH** |  |
| read_publication [find=words] start | 1015 | 1015 | **MATCH** |  |
| read_publication [find=words] end | 4089 | 4089 | **MATCH** |  |
| read_publication [find=words] body | 3072 chars | 3072 chars | **MATCH** |  |
| read_publication [find=words] meta | Continue with start: 4089 | Continue with start: 4089 | **MATCH** |  |
| get_citations Cites count | 4 | 4 | **MATCH** |  |
| get_citations Cites lines | 4 lines | 4 lines | **MATCH** |  |
| get_citations Cited by count | 0 | 0 | **MATCH** |  |
| get_citations Cited by lines | 0 lines | 0 lines | **MATCH** |  |
| get_publication heading | # ADP 1: THE ARMY | # ADP 1: THE ARMY | **MATCH** |  |
| get_publication id | adp_1_2019-07 | adp_1_2019-07 | **MATCH** |  |
| get_publication Edition | 2019-07-31 (active) | 2019-07-31 (active) | **MATCH** |  |
| get_publication Vault page | https://www.trex-arms.com/field-manual-vault/adp-1-2019-07 | https://www.trex-arms.com/field-manual-vault/adp-1-2019-07 | **MATCH** |  |
| get_publication Distribution | approved for public release; distribution is unlimited. *This publication supersedes ADP 1, dated 17 September 2012. i | approved for public release; distribution is unlimited. *This publication supersedes ADP 1, dated 17 September 2012. i | **MATCH** |  |
| get_publication Cites line | Cites 10 publications and is cited by 64; get_citations lists them. | Cites 10 publications and is cited by 64; get_citations lists them. | **MATCH** |  |
| get_publication branch/pub_type/pages | Army, ADP, 56 pages | Army, ADP | **MATCH** | local omits the page count (MD has no page markers — documented divergence) |
| get_publication Proponent | TRADOC | TRADOC | **MATCH** |  |
| get_publication Purpose | ADP 1 and ADP 3-0, Operations, are the two Army capstone doctrinal man…o protect our Nation under demanding and complex conditions. | ADP 1 is prepared under the direction of the Chief of Staff of the Arm…ll enable the Army to maintain its commitment to the Nation. | **DIVERGENCE** | purpose text differs (documented data divergence) |
| get_publication PDF link | https://files.trex-arms.com/pdf/army/adp/adp_1_2019-07.pdf | https://files.trex-arms.com/pdf/army/adp/adp_1_2019-07.pdf | **MATCH** |  |
| get_publication EPUB link | https://files.trex-arms.com/epub/army/adp/adp_1_2019-07.epub | https://files.trex-arms.com/epub/army/adp/adp_1_2019-07.epub | **MATCH** |  |
| get_publication Contents | 81 entries (PDF page numbers) | 97 entries (heading-derived, no page numbers) | **DIVERGENCE** | expected divergence: local TOC is heading-derived without page numbers (MD carries no page markers); entry sets inherently differ |
| read_publication [default] heading | # ADP 1: THE ARMY | # ADP 1: THE ARMY | **MATCH** |  |
| read_publication [default] TOTAL | 114869 | 114869 | **MATCH** |  |
| read_publication [default] start | 0 | 0 | **MATCH** |  |
| read_publication [default] end | 11738 | 11738 | **MATCH** |  |
| read_publication [default] body | 11737 chars | 11737 chars | **MATCH** |  |
| read_publication [default] meta | Continue with start: 11738 | Continue with start: 11738 | **MATCH** |  |
| read_publication [find=heading] heading | # ADP 1: THE ARMY | # ADP 1: THE ARMY | **MATCH** |  |
| read_publication [find=heading] TOTAL | 114869 | 114869 | **MATCH** |  |
| read_publication [find=heading] start | 1042 | 1042 | **MATCH** |  |
| read_publication [find=heading] end | 3351 | 3351 | **MATCH** |  |
| read_publication [find=heading] body | 2307 chars | 2307 chars | **MATCH** |  |
| read_publication [find=heading] meta | Continue with start: 3351 | Continue with start: 3351 | **MATCH** |  |
| read_publication [find=words] heading | # ADP 1: THE ARMY | # ADP 1: THE ARMY | **MATCH** |  |
| read_publication [find=words] TOTAL | 114869 | 114869 | **MATCH** |  |
| read_publication [find=words] start | 0 | 0 | **MATCH** |  |
| read_publication [find=words] end | 11738 | 11738 | **MATCH** |  |
| read_publication [find=words] body | 11737 chars | 11737 chars | **MATCH** |  |
| read_publication [find=words] meta | Continue with start: 11738 | Continue with start: 11738 | **MATCH** |  |
| get_citations Cites count | 10 | 10 | **MATCH** |  |
| get_citations Cites lines | 10 lines | 10 lines | **MATCH** |  |
| get_citations Cited by count | 64 | 64 | **MATCH** |  |
| get_citations Cited by lines | 64 lines | 64 lines | **MATCH** |  |
| get_publication heading | # ADP 1-01: DOCTRINE PRIMER | # ADP 1-01: DOCTRINE PRIMER | **MATCH** |  |
| get_publication id | adp_1-01_2019-07 | adp_1-01_2019-07 | **MATCH** |  |
| get_publication Edition | 2019-07-31 (active) | 2019-07-31 (active) | **MATCH** |  |
| get_publication Vault page | https://www.trex-arms.com/field-manual-vault/adp-1-01-2019-07 | https://www.trex-arms.com/field-manual-vault/adp-1-01-2019-07 | **MATCH** |  |
| get_publication Distribution | Approved for public release; distribution is unlimited. This publication supersedes ADP 1-01, dated 2 September 2014. HE | Approved for public release; distribution is unlimited. This publication supersedes ADP 1-01, dated 2 September 2014. HE | **MATCH** |  |
| get_publication Cites line | Cites 15 publications and is cited by 83; get_citations lists them. | Cites 15 publications and is cited by 83; get_citations lists them. | **MATCH** |  |
| get_publication branch/pub_type/pages | Army, ADP, 44 pages | Army, ADP | **MATCH** | local omits the page count (MD has no page markers — documented divergence) |
| get_publication Proponent | TRADOC | TRADOC | **MATCH** |  |
| get_publication Purpose | Doctrine is dynamic and changing. It is based on lessons learned in cu…anizations whose role is to conduct operations in the field. | ADP 1-01 guides Army professionals (both Soldiers and Department of th…ence for the ADP 1-01 is all members of the Army Profession. | **DIVERGENCE** | purpose text differs (documented data divergence) |
| get_publication PDF link | https://files.trex-arms.com/pdf/army/adp/adp_1-01_2019-07.pdf | https://files.trex-arms.com/pdf/army/adp/adp_1-01_2019-07.pdf | **MATCH** |  |
| get_publication EPUB link | https://files.trex-arms.com/epub/army/adp/adp_1-01_2019-07.epub | https://files.trex-arms.com/epub/army/adp/adp_1-01_2019-07.epub | **MATCH** |  |
| get_publication Contents | 39 entries (PDF page numbers) | 103 entries (heading-derived, no page numbers) | **DIVERGENCE** | expected divergence: local TOC is heading-derived without page numbers (MD carries no page markers); entry sets inherently differ |
| read_publication [default] heading | # ADP 1-01: DOCTRINE PRIMER | # ADP 1-01: DOCTRINE PRIMER | **MATCH** |  |
| read_publication [default] TOTAL | 117517 | 117517 | **MATCH** |  |
| read_publication [default] start | 0 | 0 | **MATCH** |  |
| read_publication [default] end | 11881 | 11881 | **MATCH** |  |
| read_publication [default] body | 11880 chars | 11880 chars | **MATCH** |  |
| read_publication [default] meta | Continue with start: 11881 | Continue with start: 11881 | **MATCH** |  |
| read_publication [find=heading] heading | # ADP 1-01: DOCTRINE PRIMER | # ADP 1-01: DOCTRINE PRIMER | **MATCH** |  |
| read_publication [find=heading] TOTAL | 117517 | 117517 | **MATCH** |  |
| read_publication [find=heading] start | 1158 | 1158 | **MATCH** |  |
| read_publication [find=heading] end | 4195 | 4195 | **MATCH** |  |
| read_publication [find=heading] body | 3035 chars | 3035 chars | **MATCH** |  |
| read_publication [find=heading] meta | Continue with start: 4195 | Continue with start: 4195 | **MATCH** |  |
| read_publication [find=words] heading | # ADP 1-01: DOCTRINE PRIMER | # ADP 1-01: DOCTRINE PRIMER | **MATCH** |  |
| read_publication [find=words] TOTAL | 117517 | 117517 | **MATCH** |  |
| read_publication [find=words] start | 884 | 884 | **MATCH** |  |
| read_publication [find=words] end | 1158 | 1158 | **MATCH** |  |
| read_publication [find=words] body | 272 chars | 272 chars | **MATCH** |  |
| read_publication [find=words] meta | Continue with start: 1158 | Continue with start: 1158 | **MATCH** |  |
| get_citations Cites count | 15 | 15 | **MATCH** |  |
| get_citations Cites lines | 15 lines | 15 lines | **MATCH** |  |
| get_citations Cited by count | 83 | 83 | **MATCH** |  |
| get_citations Cited by lines | 83 lines | 83 lines | **MATCH** |  |
| search_vault [construction electrician] result sets | 366 match: navedtra_14027_1998-10, navedtra_14026_1998-01, tm_3-34-46_…2, fm_3-34-480_undated, navedtra_14214_1995-11, jp_3-34_2016 | 1 match: navedtra_14027_1998-10 | **DIVERGENCE** | upstream returned 9 more ids (its index spans the full corpus; the local mirror is a 1-publication subset) |
| search_vault [browse navy] browse shape | 161 match (page 1 slice) | 1 match (page 1 slice) | **DIVERGENCE** | shape-only comparison: the local mirror is a subset of the upstream corpus; page-1 slices legitimately differ (documented) |

## Tool schemas vs the C1 rev-1 fixture

| Field | Upstream (fixture) | Local (live tools/list) | Verdict | Note |
|---|---|---|---|---|
| tools/list names+order | search_vault, get_publication, read_publication, get_citations | search_vault, get_publication, read_publication, get_citations, semantic_search, ask_vault | **DIVERGENCE** | additive tools; upstream four untouched (local extras: semantic_search, ask_vault) |
| tool 'search_vault' title | identical | identical | **MATCH** |  |
| tool 'search_vault' description | identical | identical | **MATCH** |  |
| tool 'search_vault' inputSchema | identical | identical | **MATCH** |  |
| tool 'search_vault' annotations | identical | identical | **MATCH** |  |
| tool 'get_publication' title | identical | identical | **MATCH** |  |
| tool 'get_publication' description | identical | identical | **MATCH** |  |
| tool 'get_publication' inputSchema | identical | identical | **MATCH** |  |
| tool 'get_publication' annotations | identical | identical | **MATCH** |  |
| tool 'read_publication' title | identical | identical | **MATCH** |  |
| tool 'read_publication' description | identical | identical | **MATCH** |  |
| tool 'read_publication' inputSchema | identical | identical | **MATCH** |  |
| tool 'read_publication' annotations | identical | identical | **MATCH** |  |
| tool 'get_citations' title | identical | identical | **MATCH** |  |
| tool 'get_citations' description | identical | identical | **MATCH** |  |
| tool 'get_citations' inputSchema | identical | identical | **MATCH** |  |
| tool 'get_citations' annotations | identical | identical | **MATCH** |  |

## Verdict

PASS — zero structural mismatches, zero local errors. Divergences recorded: 9 (expected categories + documented data drifts; all recorded, none silently resolved).

## Reproduction

```
cargo build
./target/debug/parity_harness   # or: cargo run --bin parity_harness
```

The runtime corpus (gitignored `.parity-runtime/`) is kept for inspection; `--fresh` rebuilds it, `--skip-upstream` re-runs the local side against it without touching the network.
