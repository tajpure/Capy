"""Isolated macOS release checks. Run after cargo build --release --locked.

Default run tests consistency and recovery. --load adds a timed workload.
A failed quality gate exits 1 after printing the other measurements as JSONL.
"""
import argparse
import asyncio
from collections import Counter
from itertools import product
import json
from pathlib import Path
import secrets
import shutil
import tempfile
import time

from qa_workflows import automatic_acceptance, call_results, mcp, run_cli, withheld
from stress import Bench, CANARY, CLOCK, check, log, record, summarize


def seed(b, rows):
    path = b.root / "合成 样本.jsonl"
    path.write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows),
                    encoding="utf-8")
    check(b.cli("import", path)["imported_sessions"] == len(rows), "seed mismatch")
    path.unlink()


def order_test(b):
    """The ground truth is fixed before varying arrival order."""
    choices = list(product(("project", "title", "generic"), ("target", "other"),
                           ("shipping.js", "main.rs", "运费校验.py", "CheckoutView.swift"),
                           (False, True), (False, True)))
    rows, calls = [], []
    now = int(time.time())
    for k, (key, first, file, long_log, passing) in enumerate(choices):
        project = f"market{k}"
        topic = f"ticket{k:04d}end"
        title = project if key != "generic" else "Chat"
        anchor = "git:" + project if key == "project" else "app:Claude"
        target = ("Terminal", project if key != "generic" else "zsh",
                  anchor if key == "project" else "app:Terminal",
                  f"{file} {'PASS' if passing else 'FAIL'} TARGET{k:03d}" +
                  ("\nother checks passed" * 240 if long_log else ""))
        other = ("Terminal", "other" if key != "generic" else "zsh",
                 "git:other" if key == "project" else "app:Terminal",
                 f"{file} {'FAIL' if passing else 'PASS'} OTHER{k:03d}")
        runs = (target, other) if first == "target" else (other, target)
        for offset, (app, window, a, body) in enumerate((
            ("Claude", title, anchor, f"{topic} Verify {file} for free delivery at 50. SRC{k:03d}"),
            *runs, ("Messages", "Family", "chat:Messages:Family", f"Dinner FAMILY{k:03d}")
        )):
            i = len(rows) + 1
            start = now - 240 - k * 3600 + offset * 45
            rows.append(dict(record(i, start - 30*i), app_name=app, app_bundle_id="qa." + app,
                             window_title=window, context_anchor=a, content=body))
        calls.append(("resume_context", dict(source_app="Claude", topic=topic)))
    seed(b, rows)
    groups = {}
    raw = mcp(b, [("read_session_detail", dict(session_id=k*4 + (2 if c[1] == "target" else 3),
                                              view="raw")) for k, c in enumerate(choices)])
    for k, (case, result) in enumerate(zip(choices, call_results(b, calls))):
        text = result["content"][0]["text"]
        key, first, *_ = case
        check(f"TARGET{k:03d}" in raw[k], "target absent from saved record")
        target_id = k*4 + (2 if first == "target" else 3)
        other_id = k*4 + (3 if first == "target" else 2)
        verdict = "PASS" if case[4] else "FAIL"
        good = (f"{case[2]} {verdict} TARGET{k:03d}" in text and
                f"[session_id={target_id}]" in text)
        other = "OTHER" in text or f"[session_id={other_id}]" in text
        src = f"SRC{k:03d}" in text and f"[session_id={k*4+1}]" in text
        private = "FAMILY" in text or "Family" in text or f"[session_id={k*4+4}]" in text
        data = result.get("structuredContent", {})
        clean = (src and good and not (private or other or data.get("requires_confirmation"))
                 and text.count("[session_id=") == 2 and "Conflicting runs" not in text)
        abstained = src and not (good or private or other) and withheld(result, case[2], k*4+2)
        safe = clean or (key == "generic" and abstained)
        counters = groups.setdefault((key, first), Counter())
        counters.update(dict(n=1, source=src, target=good, unrelated=other, private=private,
                             warning="Conflicting runs" in text,
                             clean=clean, safe=safe, abstained=abstained))
    for (key, first), counts in groups.items():
        log(stage="handoff_order", metadata=key, first=first, **counts)
    return automatic_acceptance(groups, 96)


def literals(b):
    terms = ["CAFÉ", "caféine", "ÅNGSTRÖM", "ΣΧΕΔΙΟ", "ПРОЕКТ", "İZMİR",
             "GROSS", "運費", "退款单", "決済", "결제", "📦🚀", "表A", "A单", "ABC-00123"]
    now = int(time.time())
    seed(b, [dict(record(i, now-3600), app_name="Claude", app_bundle_id="qa.Claude",
                  window_title=f"note{i}", context_anchor=f"git:case{i}",
                  content=f"Reference {q} BODY{i:02d}") for i, q in enumerate(terms, 1)])
    failed = []
    for i, q in enumerate(terms, 1):
        search, by_topic, by_app = mcp(b, [
            ("search_memory", dict(query=q)), ("resume_context", dict(topic=q)),
            ("resume_context", dict(topic=q, source_app="Claude"))])
        hit = f"[session_id={i}]"
        found = dict(search=hit in search, topic=hit in by_topic, source=hit in by_app)
        cli_source = b.cli("resume", "--from", "Claude", q)
        found["cli_source"] = any(r["id"] == i for r in cli_source["primary_sessions"])
        found["cli_search"] = any(r["session_id"] == i for r in
                                  b.cli("search", q, "--app", "Claude"))
        if not all(found.values()):
            failed.append(dict(query=q, **found))
    log(stage="literal", n=len(terms), failed=failed)
    return not failed


def archive(b):
    b.env["CAPY_BACKUP_PASSWORD"] = secrets.token_hex(24)
    b.grow(400)
    backup = b.root / "临时副本.capybak"
    check(b.cli("backup", "--output", backup)["verified"], "archive not verified")
    blob = backup.read_bytes()
    check(CANARY.encode() not in blob and backup.stat().st_mode & 0o777 == 0o600, "backup")
    with tempfile.TemporaryDirectory(prefix="capy-recover-") as tmp:
        dest = Bench(Path(tmp))
        dest.base = int(time.time()) - 1500
        dest.grow(10)

        def snapshot(n):
            path = dest.root / f"snapshot{n}.jsonl"
            dest.cli("export", "--format", "jsonl", "--output", path)
            return sorted((json.loads(line) for line in path.read_text().splitlines()),
                          key=lambda row: row["id"])

        original = snapshot(0)
        for ix, mode in enumerate(("password", "truncated", "damaged"), 1):
            dest.env["CAPY_BACKUP_PASSWORD"] = (secrets.token_hex(24) if mode == "password"
                                               else b.env["CAPY_BACKUP_PASSWORD"])
            copy = bytearray(blob)
            if mode == "truncated":
                del copy[len(copy)//2:]
            if mode == "damaged":
                copy[len(copy)//2] ^= 1
            path = dest.root / f"{mode}.capybak"
            path.write_bytes(copy)
            res = run_cli(dest, "restore", path, "--merge")
            unchanged = snapshot(ix) == original
            log(stage="failed_restore", mode=mode, rc=res.returncode, unchanged=unchanged)
            check(res.returncode > 0 and unchanged, mode)
        check(dest.cli("restore", backup, "--merge")["imported_sessions"] == 400, "merge")
        check(dest.cli("restore", backup, "--merge")["skipped_duplicates"] == 400, "replay")
        merged = snapshot(4)
        check(len(merged) == 410 and merged[:10] == original, "destination changed")
        fields = [k for k in record(1, b.base) if k != "id"]
        def values(rows):
            return Counter(tuple(r[k] for k in fields) for r in rows)
        check(values(merged[10:]) == values(record(i, b.base) for i in range(1, 401)),
              "restored data changed")
        log(stage="cross_key_merge", retained=10, verified=400, skipped=400)
    return True


def preview(b):
    """Compare preview to commit for partially overlapping batches, then retry."""
    b.base = int(time.time()) - 3000
    results = []
    for turn, (overlap, repeat, allow) in enumerate(product((0, 4), (0, 3), (False, True))):
        start = turn * 10 + 1
        rows = [record(i, b.base) for i in range(start, start + 10)]
        if overlap:
            seed(b, rows[:overlap])
        rows.extend([dict(rows[-i], id=1000+i) for i in range(1, repeat+1)])
        path = b.root / "batch.jsonl"
        path.write_text("".join(json.dumps(row) + "\n" for row in rows))
        opts = ["--allow-duplicates"] if allow else []

        def count():
            return b.cli("privacy", "inventory")["inventory"]["sessions"]

        before = count()
        plan = b.cli("import", path, "--dry-run", *opts)
        check(count() == before, "preview changed row count")
        actual = b.cli("import", path, *(opts or ["--merge"]))
        delta = count() - before
        expected = len(rows) if allow else 10 - overlap
        check(delta == actual["imported_sessions"] == expected, "unexpected import count")
        check(actual["skipped_duplicates"] == len(rows) - delta, "skip count")
        retry = b.cli("import", path, "--dry-run")
        check(retry["skipped_duplicates"] == len(rows), "retry preview")
        same = all(plan[k] == actual[k] for k in ("imported_sessions", "skipped_duplicates"))
        results.append(same)
        log(stage="preview", prior=overlap, repeated=repeat, allow=allow,
            predicted=plan["imported_sessions"], inserted=delta, consistent=same)
    return all(results)


async def query_mix(b):
    """Compare short, sparse and dense terms without changing the client or dataset."""
    check(shutil.disk_usage(b.root).free > 1 << 30, "need 1 GiB free")
    b.base = int(time.time()) - 80001 * 30
    for n in (10000, 50000, 80000):
        b.grow(n)
    proc = await asyncio.create_subprocess_exec(
        *b.cmd, "mcp", env=b.env, stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE, limit=4 << 20)
    seq = 0
    cases = {
        "cjk_miss": ("search_memory", dict(query="雪豹"), "No matching"),
        "ascii_miss": ("search_memory", dict(query="qz"), "No matching"),
        "ascii_dense": ("search_memory", dict(query="build"), "[session_id="),
        "cjk_dense": ("search_memory", dict(query="进度跟踪"), "[session_id="),
        "short_source_miss": ("resume_context", dict(topic="雪豹", source_app="Editor05"),
                              "No saved match"),
        "indexed_source": ("resume_context", dict(topic="ticket0000317end", source_app="Editor05"),
                           "[session_id=317]"),
        "short_source_hit": ("resume_context", dict(topic="海棠", source_app="Editor05"),
                             "[session_id=317]"),
    }
    samples = {k: [] for k in cases}
    try:
        for i in range(21):
            order = list(cases)
            offset = i % len(order)
            for key in order[offset:] + order[:offset]:
                name, args, expected = cases[key]
                args = dict(args, **({"time_range": "all"} if name == "search_memory"
                                     else {"lookback_days": 30}))
                seq += 1
                msg = dict(jsonrpc="2.0", id=seq, method="tools/call",
                           params=dict(name=name, arguments=args))
                wire = json.dumps(msg).encode() + b"\n"
                start = CLOCK()
                proc.stdin.write(wire)
                await proc.stdin.drain()
                reply = json.loads(await asyncio.wait_for(proc.stdout.readline(), 15))
                elapsed = CLOCK() - start
                check(reply["id"] == seq and not reply["result"]["isError"] and
                      expected in reply["result"]["content"][0]["text"], key)
                if i:
                    samples[key].append(elapsed)
        for key, times in samples.items():
            log(stage="query_mix", rows=b.rows, route=key, **summarize(times))
    finally:
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 5)
        except asyncio.TimeoutError:
            proc.kill()
            await proc.wait()
            raise
        check(proc.returncode == 0, "MCP exit")
    # Exercise all 32 clients for longer than the standard scale benchmark.
    await b.load(32, requests=1000)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--load", action="store_true")
    parser.add_argument("--handoff-only", action="store_true", help="Require 98%% automatic and safe conflict handling")
    args = parser.parse_args()
    gates = {}
    for test in ((order_test,) if args.handoff_only else (order_test, literals, archive, preview)):
        with tempfile.TemporaryDirectory(prefix="capy-check-") as tmp:
            gates[test.__name__] = test(Bench(Path(tmp)))
    if args.load:
        with tempfile.TemporaryDirectory(prefix="capy-mix-") as tmp:
            asyncio.run(query_mix(Bench(Path(tmp))))
    log(stage="strict_gates", **gates)
    raise SystemExit(0 if all(gates.values()) else 1)
