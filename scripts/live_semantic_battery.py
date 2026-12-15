#!/usr/bin/env python3
"""Live semantic/ask battery for a running vtrex daemon.

Drives one vtrex instance over its two HTTP surfaces (stateless MCP at
/mcp and the /api/* control API) and records what happened, with timing.
Stdlib only. Nothing here talks to the model endpoint directly; every
model call goes through the daemon like a client would.

Phases (run with --phases, comma-separated; default: all):

  surface    healthz, tools/list, unknown-tool message, /docs
  validate   argument validation for semantic_search and ask_vault
  prebuild   degraded wording while no chunk vectors exist
  build      verify -> extract -> build-index -> build-embeddings, timed,
             with a 409 single-flight probe while embeddings run
  semantic   two rounds of live semantic_search queries (timed)
  ask        two rounds of live ask_vault questions (timed)
  degrade    point [model].base_url at a dead port, confirm the
             unreachable wording, restore the config
  scan       query latency at the current vector count

Usage:
  live_semantic_battery.py --base http://HOST:PORT [--phases surface,ask]
                           [--manifest MANIFEST.json] [--log RESULTS.json]

Exit code 0 when every recorded check passed, 1 otherwise. Checks that
depend on ranking quality are recorded as WARN when the expectation misses,
so a human can review without the battery lying about a soft result.
"""
import argparse
import json
import re
import sys
import time
import urllib.error
import urllib.request

# ---------------------------------------------------------------- query sets
# (query, expected pub id) — expectations come from the corpus MANIFEST;
# a miss is a WARN (ranking quality), not a hard FAIL.
SEMANTIC_A = [
    ("army leadership", "adp_6-22_2019-07_C2"),
    ("how to perform CPR on a casualty", "md_md0532_undated"),
    ("parachute packing inspection for personnel", "tm_10-1670_1975-01"),
    ("electrical lighting circuits inside buildings", "misc_tm5_683_fac_eng_2"),
    ("global logistics and supply strategy in World War II", "cmh_1-6_1989-01"),
]
SEMANTIC_B = [
    ("information operations during combat", "atp_3-13-1_2018-10_C1"),
    ("controlling insects and preventing disease in the field", "md_md0171_undated"),
    ("respiratory illnesses and lung disorders", "md_md0568_undated"),
    ("aviation medicine for aircrew", "av_av0593_undated"),
    ("cavalry troop operations", "atp_3-20-97_2024-09"),
]
# (question, expected cited id or None, k or None)
ASK_A = [
    ("What are the core attributes and competencies of Army "
     "leadership in ADP 6-22?", "adp_6-22_2019-07_C2", None),
    ("What are the steps of CPR and how often should chest "
     "compressions be given?", "md_md0532_undated", None),
    ("What was the Phoenix Program, and who wrote the memorandum "
     "about it?", None, None),
    ("What is the capital of France?", None, None),  # out of corpus
]
ASK_B = [
    ("What does ATP 3-20.97 say about cavalry troop operations?",
     "atp_3-20-97_2024-09", None),
    ("What logistics strategy does CMH 1-6 describe for 1943-1945?",
     "cmh_1-6_1989-01", None),
    ("What are the steps of CPR?", "md_md0532_undated", 2),   # k variation
    ("Who wrote the memorandum about the Phoenix Program?", None, 12),  # k max
]

CITE_RE = re.compile(r"\[([A-Za-z0-9_\-]+)\]")
NOT_COVERED_RE = re.compile(
    r"(doesn't cover|does not cover|not covered|no passage|outside the "
    r"vault|not in the vault|cannot answer|insufficient)", re.I)


class Battery:
    def __init__(self, base, manifest=None, log_path=None):
        self.base = base.rstrip("/")
        self.manifest = manifest
        self.log_path = log_path
        self.results = []
        self.answers = []          # ask_vault answers for grounding review
        self._rpc_id = 0

    # ------------------------------------------------------------ plumbing
    def record(self, phase, name, ok, detail, ms=None):
        detail = str(detail)
        if ("Forbidden" in detail and "Host header" in detail) \
                or "Not Acceptable" in detail:
            # Transport-level rejections are never a PASS for any check.
            ok = False
        entry = {"phase": phase, "name": name,
                 "status": "PASS" if ok else ("WARN" if ok is None else "FAIL"),
                 "detail": detail, "ms": ms}
        self.results.append(entry)
        print(f"  [{entry['status']}] {phase}/{name}"
              + (f" ({ms:.0f} ms)" if ms else "") + f" — {detail[:160]}",
              flush=True)

    def http(self, path, method="GET", body=None, timeout=600, accept=None):
        data = json.dumps(body).encode() if body is not None else None
        headers = {"Content-Type": "application/json"}
        if accept:
            headers["Accept"] = accept
        req = urllib.request.Request(self.base + path, method=method, data=data,
                                     headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                raw = r.read().decode("utf-8", "replace")
                try:
                    return r.status, json.loads(raw)
                except json.JSONDecodeError:
                    return r.status, raw
        except urllib.error.HTTPError as e:
            raw = e.read().decode("utf-8", "replace")
            try:
                return e.code, json.loads(raw)
            except json.JSONDecodeError:
                return e.code, raw
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            return 0, f"transport error: {e}"

    def rpc(self, method, params=None, timeout=600):
        self._rpc_id += 1
        payload = {"jsonrpc": "2.0", "id": self._rpc_id, "method": method}
        if params is not None:
            payload["params"] = params
        status, body = self.http("/mcp", "POST", payload, timeout=timeout,
                                 accept="application/json, text/event-stream")
        # Streamable-HTTP may answer with an SSE envelope; pull the JSON out.
        if isinstance(body, str) and "data:" in body:
            for line in body.splitlines():
                if line.startswith("data:"):
                    try:
                        body = json.loads(line[5:].strip())
                        break
                    except json.JSONDecodeError:
                        continue
        if status not in (200, 202) or not isinstance(body, dict):
            return None, body if isinstance(body, dict) else {"error": str(body)[:300]}
        return body.get("result"), body.get("error")

    def tool(self, name, arguments, timeout=600):
        """Call a tool; returns (is_error, text, raw_body)."""
        result, error = self.rpc("tools/call",
                                 {"name": name, "arguments": arguments},
                                 timeout=timeout)
        raw = {"result": result, "error": error}
        if result is None:
            return True, json.dumps(error), raw
        texts = [c.get("text", "") for c in result.get("content", [])
                 if isinstance(c, dict) and c.get("type") == "text"]
        return bool(result.get("isError")), "\n".join(texts), raw

    def status(self):
        _, body = self.http("/api/status", timeout=30)
        return body if isinstance(body, dict) else {}

    def corpus_ids(self):
        if not self.manifest:
            return None
        with open(self.manifest) as fh:
            return {p["id"] for p in json.load(fh)["pubs"]}

    # --------------------------------------------------------------- phases
    def phase_surface(self):
        print("phase: surface", flush=True)
        status, body = self.http("/healthz", timeout=30)
        ok = status == 200 and isinstance(body, dict) and body.get("tools") == 6
        self.record("surface", "healthz_tools_6", ok if ok else False,
                     json.dumps(body)[:200] if isinstance(body, dict) else str(body))

        result, error = self.rpc("tools/list")
        if error and result is None:
            # some stateless servers want initialize first; try once
            self.rpc("initialize", {"protocolVersion": "2025-03-26",
                                    "capabilities": {},
                                    "clientInfo": {"name": "battery",
                                                   "version": "0"}})
            result, error = self.rpc("tools/list")
        tools = (result or {}).get("tools", []) if isinstance(result, dict) else []
        names = [t.get("name") for t in tools]
        expected_prefix = ["search_vault", "get_publication",
                           "read_publication", "get_citations"]
        additive = names[4:] == ["semantic_search", "ask_vault"]
        ok = names[:4] == expected_prefix and additive
        self.record("surface", "tools_list_6_additive",
                    ok if ok else False, f"names={names}")

        is_err, text, raw = self.tool("not_a_tool", {})
        ok = is_err or "unknown" in text.lower() or "not_a_tool" in text
        self.record("surface", "unknown_tool_message",
                    ok if ok else False, text[:200])

        status, body = self.http("/docs", timeout=30)
        ok = status == 200 and "Field Manual Vault" in str(body)
        self.record("surface", "docs_page", ok if ok else False,
                     f"status={status}")

    def phase_validate(self):
        print("phase: validate", flush=True)
        cases = [
            ("semantic_search", {"query": "", "k": 10}, "query"),
            ("semantic_search", {"query": "parachute", "k": 0}, "k"),
            ("semantic_search", {"query": "parachute", "k": 26}, "k"),
            ("ask_vault", {"question": "   ", "k": 6}, "question"),
            ("ask_vault", {"question": "What is CPR?", "k": 0}, "k"),
            ("ask_vault", {"question": "What is CPR?", "k": 13}, "k"),
        ]
        for name, args, field in cases:
            is_err, text, _ = self.tool(name, args, timeout=60)
            ok = is_err or field in text.lower() or "required" in text.lower() \
                or "1..=" in text or "invalid" in text.lower()
            self.record("validate", f"{name}_{field}", ok if ok else False,
                        text[:200].replace("\n", " "))

    def phase_prebuild(self):
        print("phase: prebuild", flush=True)
        st = self.status()
        rows = {r["check"]: r for r in st.get("rows", [])}
        sem = rows.get("semantic (v1.1)", {})
        self.record("prebuild", "readiness_row",
                    sem.get("ready") is False,
                    sem.get("detail", ""))
        is_err, text, _ = self.tool("semantic_search",
                                    {"query": "parachute", "k": 5}, timeout=120)
        ok = "vector" in text.lower() or "build" in text.lower()
        self.record("prebuild", "semantic_no_vectors_wording",
                    ok if ok else False, text[:220].replace("\n", " "))
        is_err, text, _ = self.tool("ask_vault",
                                    {"question": "What is CPR?", "k": 6},
                                    timeout=120)
        ok = "vector" in text.lower() or "build" in text.lower()
        self.record("prebuild", "ask_no_vectors_wording",
                    ok if ok else False, text[:220].replace("\n", " "))

    def _wait_action(self, action, timeout_s, poll_s=5):
        """Poll /api/status until the named action finishes. Returns
        (phase, message, finished_ms, wall_s)."""
        t0 = time.time()
        deadline = t0 + timeout_s
        last = ""
        while time.time() < deadline:
            time.sleep(poll_s)
            st = self.status()
            prog = st.get("action", {})
            if prog.get("action") == action and prog.get("phase") in ("done", "error"):
                return (prog.get("phase"), prog.get("message", ""),
                        prog.get("finished_ms"), time.time() - t0)
            last = f"{prog.get('phase')} {prog.get('done')}/{prog.get('total')} {prog.get('message', '')[:80]}"
            print(f"    ... {action}: {last}", flush=True)
        return ("timeout", last, None, time.time() - t0)

    def phase_build(self):
        print("phase: build", flush=True)
        steps = [
            ("/api/verify", "verify", 600),
            ("/api/extract", "extract", 900),
            ("/api/build-index", "build-index", 1800),
        ]
        for path, action, timeout_s in steps:
            status, body = self.http(path, "POST", {}, timeout=60)
            if status == 409:
                self.record("build", f"{action}_start", False,
                            "409 — another action already running")
                return
            ok = status == 202 or status == 200
            self.record("build", f"{action}_start", ok if ok else False,
                        f"status={status} {str(body)[:120]}")
            phase, message, finished_ms, wall = self._wait_action(action, timeout_s)
            ok = phase == "done"
            self.record("build", action, ok if ok else False,
                        (message or phase)[:220].replace("\n", " "),
                        ms=(finished_ms if finished_ms else wall * 1000))

        # embeddings: long-running; probe 409 while it runs, then wait
        status, body = self.http("/api/build-embeddings", "POST", {}, timeout=60)
        self.record("build", "embeddings_start",
                    status in (200, 202), f"status={status} {str(body)[:120]}")
        time.sleep(8)
        status2, body2 = self.http("/api/verify", "POST", {}, timeout=30)
        self.record("build", "single_flight_409",
                    status2 == 409, f"second action status={status2}")
        phase, message, finished_ms, wall = self._wait_action(
            "build-embeddings", 5400, poll_s=15)
        ok = phase == "done"
        self.record("build", "build-embeddings", ok if ok else False,
                    (message or phase)[:220].replace("\n", " "),
                    ms=(finished_ms if finished_ms else wall * 1000))

    def phase_semantic(self):
        print("phase: semantic", flush=True)
        for round_name, queries in (("a", SEMANTIC_A), ("b", SEMANTIC_B)):
            for query, expected in queries:
                t0 = time.time()
                is_err, text, _ = self.tool("semantic_search",
                                            {"query": query, "k": 10},
                                            timeout=120)
                ms = (time.time() - t0) * 1000
                if is_err:
                    self.record("semantic", f"r{round_name}:{query[:40]}", False,
                                text[:220].replace("\n", " "), ms)
                    continue
                ids = re.findall(r"id:\s*([A-Za-z0-9_\-]+)", text)
                pos = ids.index(expected) + 1 if expected in ids else None
                ok = pos is not None and pos <= 5
                status = True if ok else None
                self.record("semantic", f"r{round_name}:{query[:40]}",
                            status,
                            f"expected {expected} at rank {pos}; "
                            f"top={ids[:3]}", ms)
        # edge: k bounds on a real query
        is_err, text, _ = self.tool("semantic_search",
                                    {"query": "parachute", "k": 1}, timeout=120)
        self.record("semantic", "k=1", not is_err, text[:160].replace("\n", " "))

    def phase_ask(self):
        print("phase: ask", flush=True)
        ids = self.corpus_ids()
        for round_name, questions in (("a", ASK_A), ("b", ASK_B)):
            for question, expected, k in questions:
                args = {"question": question, "k": k} if k else {"question": question}
                t0 = time.time()
                is_err, text, _ = self.tool("ask_vault", args, timeout=400)
                ms = (time.time() - t0) * 1000
                if is_err:
                    self.record("ask", f"r{round_name}:{question[:40]}", False,
                                text[:220].replace("\n", " "), ms)
                    continue
                cites = CITE_RE.findall(text)
                has_sources = "Sources:" in text or "sources" in text.lower()
                out_of_corpus = expected is None and "France" in question
                if out_of_corpus:
                    ok = bool(NOT_COVERED_RE.search(text)) and \
                        not [c for c in cites if ids and c in ids]
                    detail = f"not-covered wording found={bool(NOT_COVERED_RE.search(text))}"
                elif expected is None:
                    valid = [c for c in cites if ids is None or c in ids]
                    if NOT_COVERED_RE.search(text):
                        ok = None  # honest not-covered; investigate why
                        detail = f"answered not-covered despite coverage: {text[:140]}"
                    else:
                        ok = bool(valid) and has_sources
                        detail = (f"cited={cites[:6]} valid={valid[:4]} "
                                  f"sources={has_sources}")
                else:
                    ok = (expected in cites) and has_sources
                    detail = (f"cited={cites[:6]} expected={expected} "
                              f"sources={has_sources}")
                self.record("ask", f"r{round_name}:{question[:40]}",
                            ok if ok else False, detail, ms)
                self.answers.append({"round": round_name, "question": question,
                                     "k": k, "answer": text, "cites": cites})

    def phase_degrade(self):
        print("phase: degrade", flush=True)
        status, cfg = self.http("/api/config", timeout=30)
        if status != 200 or not isinstance(cfg, dict):
            self.record("degrade", "config_get", False, str(cfg)[:160])
            return
        original = json.loads(json.dumps(cfg))
        cfg["model"]["base_url"] = "http://127.0.0.1:9/v1"
        status, body = self.http("/api/config", "PUT", cfg, timeout=30)
        self.record("degrade", "config_put_dead_port",
                    status in (200, 204), f"status={status}")
        if status not in (200, 204):
            return
        is_err, text, _ = self.tool("semantic_search",
                                    {"query": "parachute", "k": 5}, timeout=300)
        # Degradation text is a non-error Outcome::Text by design, so the
        # check is the wording, not the isError flag.
        ok = ("unreachable" in text.lower() or "connect" in text.lower()
              or "attempts" in text.lower())
        self.record("degrade", "semantic_unreachable_wording",
                    ok if ok else False, text[:220].replace("\n", " "))
        is_err, text, _ = self.tool("ask_vault",
                                    {"question": "What is CPR?", "k": 6},
                                    timeout=300)
        ok = ("unreachable" in text.lower() or "connect" in text.lower()
              or "attempts" in text.lower())
        self.record("degrade", "ask_unreachable_wording",
                    ok if ok else False, text[:220].replace("\n", " "))
        status, body = self.http("/api/config", "PUT", original, timeout=30)
        self.record("degrade", "config_restore",
                    status in (200, 204), f"status={status}")
        is_err, text, _ = self.tool("semantic_search",
                                    {"query": "parachute", "k": 5}, timeout=120)
        self.record("degrade", "semantic_works_again",
                    not is_err, text[:160].replace("\n", " "))

    def phase_scan(self):
        print("phase: scan", flush=True)
        for query in ("parachute inspection", "army leadership", "CPR steps"):
            t0 = time.time()
            is_err, text, _ = self.tool("semantic_search",
                                        {"query": query, "k": 10}, timeout=120)
            ms = (time.time() - t0) * 1000
            self.record("scan", query, not is_err,
                        ("ok" if not is_err else text[:160]), ms)

    # ----------------------------------------------------------------- main
    def run(self, phases):
        runners = {
            "surface": self.phase_surface,
            "validate": self.phase_validate,
            "prebuild": self.phase_prebuild,
            "build": self.phase_build,
            "semantic": self.phase_semantic,
            "ask": self.phase_ask,
            "degrade": self.phase_degrade,
            "scan": self.phase_scan,
        }
        for name in phases:
            runners[name]()
        return self.summarize()

    def summarize(self):
        fails = [r for r in self.results if r["status"] == "FAIL"]
        warns = [r for r in self.results if r["status"] == "WARN"]
        passes = [r for r in self.results if r["status"] == "PASS"]
        print(f"\nSUMMARY: {len(passes)} PASS, {len(warns)} WARN, {len(fails)} FAIL",
              flush=True)
        for r in fails:
            print(f"  FAIL {r['phase']}/{r['name']}: {r['detail'][:200]}", flush=True)
        out = {"results": self.results, "answers": self.answers,
               "summary": {"pass": len(passes), "warn": len(warns),
                           "fail": len(fails)}}
        if self.log_path:
            with open(self.log_path, "w") as fh:
                json.dump(out, fh, indent=1)
            print(f"results written to {self.log_path}", flush=True)
        return 1 if fails else 0


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--base", default="http://127.0.0.1:18420")
    ap.add_argument("--phases", default="surface,validate,prebuild,build,"
                                       "semantic,ask,degrade,scan")
    ap.add_argument("--manifest")
    ap.add_argument("--log")
    args = ap.parse_args()
    battery = Battery(args.base, args.manifest, args.log)
    sys.exit(battery.run(args.phases.split(",")))


if __name__ == "__main__":
    main()