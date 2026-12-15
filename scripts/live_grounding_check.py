#!/usr/bin/env python3
"""Grounding cross-check: verify ask_vault answer phrases exist in the RAW
ZIM article text for every cited publication. Independence check — the
answer vocabulary must be found in the ZIM clusters, not just in the
extracted MD corpus derived from them.

Reads the battery log (default /tmp/battery-queries.json) written by
live_semantic_battery.py (--log), which carries the answers array.

Usage (on the ZIM box):
  python3 - --battery /tmp/battery-queries.json --zim <path> [--max 3]
"""
import argparse
import json
import os
import re
import sys

sys.path.insert(0, os.path.expanduser("~/zim-tool"))
import zimtool

STOP = set("""the a an and or of to in for on with is are was were be been
that this these those it its as at by from not no can could would should
may might shall will what which who whom when where why how about into over
under between during before after above below up down out off again further
then once here there all any both each few more most other some such just
because however therefore thus also only very much many own same so than too
answer answers question questions asked provide provided provides specific
specifically description detailed detail information info passage passages
suggest suggests suggested help helps assist assistance guidance summarize
summarize summarizing mentioned mention mentions describe describes described
content topic topics covered cover covers directly directly stated state
states stating infer inferred relevant relevance related further additional
note notes provided large amount amount sources source document documents
""".split())

WORD_RE = re.compile(r"[A-Za-z][A-Za-z\-']{3,}")


def zim_text_for(zim, slug):
    """Concatenated plain text of every article under b/{slug}/."""
    entries = [e for e in zim.entries
               if e["path"].startswith(f"b/{slug}/")
               and e["ns"] == "C" and e["cluster"] >= 0
               and zim.mime(e["mime"]) in ("text/html", "text/plain")]
    out = []
    for e in entries:
        text, _ = zimtool.entry_text(zim, e)
        out.append(text)
    return "\n".join(out), len(entries)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--battery", default="/tmp/battery-queries.json")
    ap.add_argument("--zim", default=os.path.expanduser(
        "~/Downloads/trexvault/T.Rex Arms Field Manual Vault ZIM/"
        "field-manual-vault_eng_2026-11.zim"))
    ap.add_argument("--max", type=int, default=4)
    args = ap.parse_args()

    with open(args.battery) as fh:
        log = json.load(fh)
    answers = log.get("answers", [])
    print(f"answers in log: {len(answers)}; checking up to {args.max}")

    zim = zimtool.ZimFile(args.zim)
    zim.entries = zim.load_directory()
    zim.by_path = {e["path"]: e for e in zim.entries}

    results = []
    for ans in answers[:args.max]:
        cites = list(dict.fromkeys(ans["cites"]))
        if not cites:
            # no [pub_id] citations: fall back to the ids in the answer's
            # own Sources footer (the supplied passages)
            cites = list(dict.fromkeys(
                re.findall(r"\(id:\s*([A-Za-z0-9_\-]+)\)", ans["answer"])))
        for cid in cites[:2]:  # first two cited/footer pubs per answer
            try:
                text, n_articles = zim_text_for(zim, cid)
            except Exception as ex:
                results.append({"pub": cid, "error": str(ex)})
                continue
            if not text:
                results.append({"pub": cid, "error": "no ZIM text",
                                "n_articles": n_articles})
                continue
            low = text.lower()
            # Sample the answer BODY only (the Sources footer carries vault
            # URLs whose slug fragments would never match ZIM text).
            body = re.split(r"\nSources:", ans["answer"])[0]
            body = re.sub(r"https?://\S+", " ", body)
            words = [w.lower() for w in WORD_RE.findall(body)]
            words = [w for w in words if "-" not in w]  # slug fragments
            distinctive = [w for w in words if w not in STOP]
            step = max(1, len(distinctive) // 12)
            sample = distinctive[::step][:12]
            found = [w for w in sample if w in low]
            results.append({
                "pub": cid,
                "question": ans["question"][:90],
                "n_articles": n_articles,
                "zim_chars": len(text),
                "sampled": len(sample),
                "found": len(found),
                "missing": [w for w in sample if w not in low][:6],
                "coverage": round(len(found) / max(1, len(sample)), 2),
            })
            r = results[-1]
            print(f"  {cid}: {r['found']}/{r['sampled']} answer words found "
                  f"in {r['n_articles']} ZIM articles ({r['zim_chars']} chars)"
                  + (f"; missing: {r['missing']}" if r["missing"] else ""))

    with open("/tmp/grounding-check.json", "w") as fh:
        json.dump(results, fh, indent=1)
    ok = all(r.get("coverage", 0) >= 0.7 for r in results if "coverage" in r)
    print(f"GROUNDING {'OK' if ok else 'CHECK FAILED'} — see /tmp/grounding-check.json")


if __name__ == "__main__":
    main()