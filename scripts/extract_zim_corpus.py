#!/usr/bin/env python3
"""Extract a vtrex-compatible MD corpus from the T.REX Field Manual Vault ZIM.

Shape matches the repo fixtures exactly:
  corpus/index.csv          16-column catalog, sha256_md = hash of the .md CONTENT
  corpus/MD/{fam}/{id}.zip  deflate zip carrying exactly one {id}.md entry
  corpus/MANIFEST.json      provenance + per-pub stats (battery grounding checks)

Usage:
  extract_corpus.py --limit N [--seed S] [--all]
Deterministic: with --limit, samples N pub slugs from the sorted list with a
seeded shuffle. Resume-safe: an existing zip is kept and re-stat'd, not rebuilt.
"""
import argparse
import csv
import hashlib
import html as html_mod
import json
import os
import random
import re
import sys
import time
import zipfile

sys.path.insert(0, "/home/martin/zim-tool")
import zimtool

ZIM = ("/home/martin/Downloads/trexvault/T.Rex Arms Field Manual Vault ZIM/"
       "field-manual-vault_eng_2026-11.zim")
OUT = os.path.expanduser("~/vtrex-live/corpus")

HEADER = ("id,designation,title,edition_date,status,collection,"
          "branch,pub_type,family,group,pdf_path,epub_path,md_path,"
          "sha256_pdf,sha256_epub,sha256_md")

DESIG_RE = re.compile(r'<span class="desig">([^<]+)</span>')
TITLE_RE = re.compile(r"(?is)<title>(.*?)</title>")
META_RE = re.compile(
    r"(?P<date>[^·\n]+?) · (?P<cat>[^/·\n]+?) / (?P<sub>[^·\n]+?)"
    r" · (?P<status>\w+)")
CH_RE = re.compile(r"^b/[^/]+/text/ch\d+\.xhtml$")
SKIP_FILES = {"cover.xhtml", "trex.xhtml"}


def html_to_md(data: bytes) -> str:
    """Convert article XHTML to Markdown, preserving heading structure."""
    s = data.decode("utf-8", "replace")
    s = re.sub(r"(?s)<!--.*?-->", "", s)
    s = re.sub(r"(?is)<(script|style)[^>]*>.*?</\1>", "", s)

    def heading(m):
        level = int(m.group(1))
        inner = re.sub(r"<[^>]+>", "", m.group(2))
        inner = html_mod.unescape(inner)
        inner = re.sub(r"\s+", " ", inner).strip()
        return "\n" + "#" * level + " " + inner + "\n"

    s = re.sub(r"(?is)<h([1-6])[^>]*>(.*?)</h\1>", heading, s)
    s = re.sub(r"(?i)<li[^>]*>", "\n- ", s)
    s = re.sub(r"(?i)</(p|div|section|article|header|footer|tr|ul|ol|table|"
               r"blockquote|pre|figure|figcaption|nav|main|body|html|h[1-6])>",
               "\n\n", s)
    s = re.sub(r"(?i)<br[^>]*>", "\n", s)
    s = re.sub(r"(?i)</t[dh]>", " | ", s)
    s = re.sub(r"<[^>]+>", "", s)
    s = html_mod.unescape(s)
    s = re.sub(r"[ \t\r\f\v]+", " ", s)
    s = re.sub(r" ?\n ?", "\n", s)
    s = re.sub(r"\n{3,}", "\n\n", s)
    return s.strip()


def slugify(text: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return s or "uncategorized"


def pub_type_of(desig: str) -> str:
    m = re.match(r"([A-Za-z]+)", desig or "")
    tok = m.group(1).upper() if m else ""
    known = {"FM", "ATP", "TM", "TC", "JP", "MCRP", "AASTP", "STANAG",
             "MCWP", "MCRP", "FTP", "ATP"}
    return tok if tok.upper() in {t.upper() for t in known} else "other"


def branch_of(sub: str) -> str:
    low = (sub or "").lower()
    if "joint" in low or "nato" in low or "dod" in low:
        return "joint"
    if "marine" in low:
        return "usmc"
    if "navy" in low:
        return "navy"
    if "air force" in low or "af" == low.strip():
        return "af"
    if "army" in low:
        return "army"
    return ""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--limit", type=int, default=0)
    ap.add_argument("--seed", type=int, default=20261215)
    ap.add_argument("--all", action="store_true")
    ap.add_argument("--out", default=None)
    args = ap.parse_args()
    global OUT
    if args.out:
        OUT = args.out

    t_start = time.time()
    zim = zimtool.ZimFile(ZIM)
    entries = zim.load_directory()
    print(f"directory loaded: {len(entries)} entries in "
          f"{time.time() - t_start:.1f}s", flush=True)

    # Group text articles by publication slug; find index pages.
    by_pub = {}
    index_html = {}
    for e in entries:
        if e["ns"] != "C" or e["redirect"] is not None or e["cluster"] < 0:
            continue
        parts = e["path"].split("/")
        if len(parts) >= 2 and parts[0] == "b":
            slug = parts[1]
            if e["path"].endswith("index.html"):
                index_html[slug] = e
            elif CH_RE.match(e["path"]) and \
                    os.path.basename(e["path"]) not in SKIP_FILES:
                by_pub.setdefault(slug, []).append(e)

    slugs = sorted(s for s in by_pub if s in index_html)
    print(f"publications with chapters: {len(slugs)} "
          f"(index pages: {len(index_html)})", flush=True)

    if args.all:
        picked = slugs
    else:
        n = args.limit or 100
        rnd = random.Random(args.seed)
        shuffled = slugs[:]
        rnd.shuffle(shuffled)
        picked = sorted(shuffled[:n])
    print(f"selected {len(picked)} publications (seed {args.seed})", flush=True)

    os.makedirs(OUT, exist_ok=True)
    rows = []
    manifest_pubs = []
    reads = 0
    t0 = time.time()
    skipped = []

    for i, slug in enumerate(picked, 1):
        try:
            idx_text, _ = zimtool.entry_text(zim, index_html[slug])
            idx_raw = zim.read_blob(index_html[slug]["cluster"],
                                    index_html[slug]["blob"])
            reads += 1
            desig_m = DESIG_RE.search(idx_raw.decode("utf-8", "replace"))
            desig = html_mod.unescape(desig_m.group(1)).strip() \
                if desig_m else slug
            title_m = TITLE_RE.search(idx_raw.decode("utf-8", "replace"))
            title = html_mod.unescape(title_m.group(1)).strip() \
                if title_m else desig
            meta_parts = [p.strip() for p in idx_text.split(" · ")]
            date = cat = sub = status = ""
            if len(meta_parts) >= 3:
                m = re.search(r"(undated|\d{4}(?:-\d{2}(?:-\d{2})?)?)\s*$",
                              meta_parts[0])
                if m:
                    date = m.group(1)
                cs = meta_parts[1].split("/")
                cat = cs[0].strip()
                sub = "/".join(cs[1:]).strip() if len(cs) > 1 else ""
                sm = re.match(r"(\w+)", meta_parts[2])
                status = sm.group(1) if sm else ""
            if not cat:
                cat, status = "Uncategorized", "active"
            if date.lower() == "undated":
                date = ""

            fam = slugify(cat)
            zip_rel = f"MD/{fam}/{slug}.zip"
            zip_path = os.path.join(OUT, zip_rel)
            md_name = f"{slug}.md"

            if os.path.exists(zip_path):
                with zipfile.ZipFile(zip_path) as zf:
                    md_bytes = zf.read(md_name)
                stat = "resumed"
            else:
                chapters = sorted(by_pub[slug],
                                  key=lambda e: int(
                                      re.search(r"ch(\d+)", e["path"]).group(1)))
                chunks = [f"# {desig} — {title}\n"]
                for e in chapters:
                    data = zim.read_blob(e["cluster"], e["blob"])
                    reads += 1
                    body = html_to_md(data)
                    if body:
                        chunks.append(body)
                if len(chunks) == 1:
                    skipped.append(slug)
                    continue
                md_bytes = ("---\n"
                            f"id: {slug}\n"
                            f"designation: {desig}\n"
                            f"title: {title}\n"
                            "---\n\n"
                            + "\n\n".join(chunks) + "\n").encode("utf-8")
                os.makedirs(os.path.dirname(zip_path), exist_ok=True)
                tmp = zip_path + ".tmp"
                with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as zf:
                    zf.writestr(md_name, md_bytes)
                os.replace(tmp, zip_path)
                stat = "extracted"

            sha = hashlib.sha256(md_bytes).hexdigest()
            rows.append([slug, desig, title, date, status or "active",
                         "zim-mirror-2026-11", branch_of(sub),
                         pub_type_of(desig), cat, sub or "G",
                         "", "", f"{zip_rel}/{md_name}", "", "", sha])
            manifest_pubs.append({
                "id": slug, "designation": desig, "title": title,
                "family": cat, "group": sub, "status": status,
                "edition_date": date, "n_chapters": len(by_pub[slug]),
                "n_chars": len(md_bytes), "sha256_md": sha, "stat": stat,
            })
        except Exception as ex:  # keep going; record skips
            skipped.append(f"{slug}: {ex}")

        if i % 25 == 0 or i == len(picked):
            zim._cluster_cache.clear()
            dt = time.time() - t0
            print(f"  {i}/{len(picked)} pubs in {dt:.0f}s "
                  f"({i / max(dt, 0.001):.1f} pubs/s), "
                  f"{sum(p['n_chars'] for p in manifest_pubs) / 1e6:.1f} MB md",
                  flush=True)

    if not rows:
        print("nothing extracted", flush=True)
        sys.exit(1)

    with open(os.path.join(OUT, "index.csv"), "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(HEADER.split(","))
        w.writerows(rows)
    with open(os.path.join(OUT, "MANIFEST.json"), "w") as fh:
        json.dump({"zim": ZIM,
                   "zim_size": os.path.getsize(ZIM),
                   "selected": len(picked), "seed": args.seed,
                   "extracted_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
                   "skipped": skipped[:50],
                   "pubs": manifest_pubs}, fh, indent=1)

    total_chars = sum(p["n_chars"] for p in manifest_pubs)
    print(f"DONE: {len(rows)} pubs, {total_chars / 1e6:.1f} MB md, "
          f"skipped {len(skipped)}, total {time.time() - t_start:.0f}s",
          flush=True)
    print(f"index.csv + MANIFEST.json written to {OUT}", flush=True)


if __name__ == "__main__":
    main()