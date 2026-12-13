"""Repeatable black-box checks for an isolated release build. Run after cargo build --release --locked."""
import asyncio
from collections import Counter
from contextlib import AsyncExitStack
from concurrent.futures import ThreadPoolExecutor
import fcntl
import json
import os
from pathlib import Path
import secrets
import select
import shutil
import struct
import subprocess
import tempfile
import termios
import threading
import time

from stress import Bench, CANARY, check, log, record


def call_results(b, calls):
    wire = "".join(json.dumps(dict(jsonrpc="2.0", id=i, method="tools/call",
                                   params=dict(name=name, arguments=args))) + "\n"
                   for i, (name, args) in enumerate(calls))
    out = subprocess.run([*b.cmd, "mcp"], env=b.env, input=wire, text=True,
                         capture_output=True, timeout=30, check=True)
    replies = [json.loads(s) for s in out.stdout.splitlines()]
    check([r["id"] for r in replies] == list(range(len(calls))), "lost or reordered replies")
    check(all(not r["result"]["isError"] for r in replies), "unexpected tool error")
    return [r["result"] for r in replies]


def mcp(b, calls):
    return [r["content"][0]["text"] for r in call_results(b, calls)]


def withheld(result, filename, first_id):
    """Require both references, no recommendation and no related excerpt."""
    data = result.get("structuredContent", {})
    text = result["content"][0]["text"]
    return (data.get("status") == "ambiguous" and data.get("requires_confirmation") is True
            and "recommended_session" in data and data["recommended_session"] is None
            and data.get("conflicts") == [dict(file=filename.lower(), session_ids=[first_id, first_id+1])]
            and f"#{first_id} #{first_id+1}" in text and "No result selected" in text
            and "## Related excerpts" not in text)


def automatic_acceptance(groups, expected):
    """Score abstention as safe when appropriate, never as automatic success."""
    totals = sum(groups.values(), Counter())
    check(totals["n"] == expected, "incomplete handoff grid")
    required = (98 * totals["n"] + 99) // 100
    automatic = totals["clean"] >= required
    safe = totals["safe"] == totals["n"]
    log(stage="automatic_handoff", n=totals["n"], clean=totals["clean"],
        percent=round(100 * totals["clean"] / totals["n"], 2),
        abstained=totals["abstained"], unrelated=totals["unrelated"], private=totals["private"],
        required=required, threshold_percent=98, automatic_met=automatic, safety_met=safe)
    return automatic and safe


def workflows(b):
    # Balanced grid. Each task uses its own slice, with a gap beyond the linking window.
    now = int(time.time())
    cases, rows = [], []
    for anchor in ("explicit", "titles", "generic"):
        for filename in ("shipping.js", "main.rs", "运费校验.py", "CheckoutView.swift"):
            for extra in ("short", "long"):
                # Cases have unique topics so a single history can hold the entire grid.
                n = len(cases)
                topic = f"ticket{n:04d}end"
                label = f"market{n}"
                title = label if anchor != "generic" else "Chat"
                right = "git:" + label if anchor == "explicit" else "app:Terminal"
                wrong = "git:other" if anchor == "explicit" else "app:Terminal"
                cases.append((anchor, filename, extra, topic))
                for app, window, key, content in (
                    ("Claude", title, right if anchor == "explicit" else "app:Claude",
                     f"{topic} Verify {filename} for free delivery at 50. SOURCE{n:02}"),
                    ("Terminal", title if anchor != "generic" else "zsh", right,
                     f"{filename} FAIL expected 0 got 5 CORRECT{n:02}" +
                     ("\nother checks passed" * 90 if extra == "long" else "")),
                    ("Terminal", "other" if anchor != "generic" else "zsh", wrong,
                     f"{filename} PASS UNRELATED{n:02}"),
                    ("Messages", "Family", "chat:Messages:Family", f"Dinner FAMILY{n:02}"),
                ):
                    i = len(rows) + 1
                    ts = now - 240 - n * 3600 + (i - 1) % 4 * 45
                    rows.append(dict(record(i, ts - 30*i), app_name=app, app_bundle_id="qa." + app,
                                     window_title=window, context_anchor=key, content=content))
    path = b.root / "tasks.jsonl"
    path.write_text("".join(json.dumps(r) + "\n" for r in rows))
    check(b.cli("import", path)["imported_sessions"] == len(rows), "task import failed")
    results = call_results(b, [("resume_context", dict(topic=c[-1], source_app="Claude")) for c in cases])
    raw = mcp(b, [("read_session_detail", dict(session_id=4*i+2, view="raw"))
                  for i in range(len(cases))])
    stats = {}
    for i, ((anchor, filename, extra, _), result) in enumerate(zip(cases, results)):
        text = result["content"][0]["text"]
        source = f"SOURCE{i:02}" in text and f"[session_id={4*i+1}]" in text
        check(f"CORRECT{i:02}" in raw[i], "expected failure missing from saved data")
        hit = f"{filename} FAIL expected 0 got 5 CORRECT{i:02}" in text and f"[session_id={4*i+2}]" in text
        unrelated = "UNRELATED" in text or f"[session_id={4*i+3}]" in text
        family = "FAMILY" in text or "Family" in text or f"[session_id={4*i+4}]" in text
        clean = (source and hit and not (family or unrelated)
                 and not result.get("structuredContent", {}).get("requires_confirmation")
                 and text.count("[session_id=") == 2 and "Conflicting runs" not in text)
        abstained = source and not (hit or unrelated or family) and withheld(result, filename, 4*i+2)
        safe = clean or (anchor == "generic" and abstained)
        stats.setdefault(anchor, Counter()).update(dict(n=1, source=source, hit=hit,
                                                      unrelated=unrelated, family=family, private=family,
                                                      abstained=abstained, clean=clean, safe=safe))
        log(stage="case", anchor=anchor, filename=filename, length=extra, source=source,
            hit=hit, unrelated=unrelated, family=family, clean=clean, safe=safe,
            linked=f"session_id={4*i+2}]" in text, warning="Project unverified" in text)
    log(stage="quality", by_metadata=stats)
    return automatic_acceptance(stats, 24)


def terminal_modes():
    """Exercise actual TTY paths, including cancel before the first save."""
    for cols, rows in ((40, 12), (80, 24), (120, 35)):
        with tempfile.TemporaryDirectory(prefix="capy-mode-") as tmp:
            b = Bench(Path(tmp))
            for keys in (b"\x1b", b"\x1b[B\r"):
                master, slave = os.openpty()
                try:
                    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
                    with subprocess.Popen([*b.cmd, "mode"], env=dict(b.env, TERM="xterm-256color"),
                                          stdin=slave, stdout=slave, stderr=slave) as proc:
                        try:
                            buf = b""
                            deadline = time.monotonic() + 10
                            while b"Esc Cancel" not in buf and proc.poll() is None:
                                check(time.monotonic() < deadline, "mode menu did not render")
                                if select.select([master], [], [], 0.25)[0]:
                                    buf += os.read(master, 8192)
                            expected = (b"Full", b"Balanced", b"Lite", b"7 days", b"Enter Apply",
                                        b"Esc Cancel", b"TextEdit only", b"Text only")
                            check(all(t in buf for t in expected), f"truncated menu at {cols} columns")
                            os.write(master, keys)
                            check(proc.wait(timeout=8) == 0, "mode command failed")
                        finally:
                            if proc.poll() is None:
                                proc.kill()
                finally:
                    os.close(master)
                    os.close(slave)
                if keys == b"\x1b":
                    check(not (b.root / "config.toml").exists(), "cancel wrote settings")
                else:
                    cfg = b.cli("mode")
                    check(cfg["capture_mode"].lower() == "balanced" and not cfg["save_images"],
                          "mode selection failed")
            log(stage="pty", rows=rows, cols=cols, complete_hints=True,
                cancel_without_save=True, applied="balanced")


def terminal_start():
    """Simulate a slow daemon without accessing Keychain or capturing the screen."""
    with tempfile.TemporaryDirectory(prefix="capy-start-") as tmp:
        b = Bench(Path(tmp))
        b.data.mkdir()
        (b.data / "capy.db").touch()
        b.cmd[0] = shutil.copy2(b.cmd[0], b.root / "capy")
        daemon = b.root / "capyd"
        daemon.write_text("#!/bin/sh\nexit 42\n")
        daemon.chmod(0o700)
        failed = subprocess.run([*b.cmd, "start"], env=b.env, capture_output=True, timeout=3)
        check(failed.returncode and b"42" in failed.stderr and b"capyd.log" in failed.stderr,
              "startup failure should report the child exit status and log")
        daemon.write_text("""#!/usr/bin/env python3
import fcntl, os, time
from pathlib import Path
root = Path.home()
with (root / "data/capyd.pid").open("w") as pid:
    print(os.getpid(), file=pid, flush=True)
    time.sleep(5)  # Stale/unlocked PID must not count as ready.
    fcntl.flock(pid, fcntl.LOCK_EX)
    for _ in range(200):
        if (root / "stop").exists():
            break
        time.sleep(.05)
""")
        master, slave = os.openpty()
        try:
            def expect(token, seconds=10):
                data = b""
                deadline = time.monotonic() + seconds
                while token not in data:
                    check(time.monotonic() < deadline, f"missing {token!r}: {data[-500:]!r}")
                    if select.select([master], [], [], .2)[0]:
                        data += os.read(master, 8192)
                return data

            with subprocess.Popen(b.cmd, env=dict(b.env, NO_COLOR="1", CAPY_NO_MENU_BAR="1"),
                                  stdin=slave, stdout=slave, stderr=slave) as proc:
                try:
                    expect(b"1. Start")
                    os.write(master, b"1")
                    expect(b"Starting Capy")
                    os.write(master, b"\r")  # Must not trigger Stop when home reopens.
                    output = expect(b"Running")
                    check(b"4s" in output and b"Starting Capy" in output, "premature readiness")
                    # Permission warnings require acknowledgement on some test hosts.
                    if b"Daemon started" in output:
                        os.write(master, b"\r")
                    if b"1. Stop" not in output:
                        expect(b"1. Stop")
                    (b.root / "stop").touch()
                    expect(b"1. Start", 3)
                    os.write(master, b"q")
                    check(proc.wait(timeout=3) == 0, "could not exit home")
                finally:
                    (b.root / "stop").touch()
                    if proc.poll() is None:
                        proc.kill()
        finally:
            os.close(master)
            os.close(slave)
        log(stage="pty_start", delayed_start=True, external_stop=True)


def parallel(n, job):
    start = threading.Barrier(n)

    def worker(i):
        start.wait(timeout=10)
        return job(i)

    with ThreadPoolExecutor(max_workers=n) as pool:
        return list(pool.map(worker, range(n)))


def run_cli(b, *args):
    return subprocess.run([*b.cmd, *args, "--json"], env=b.env, capture_output=True,
                          stdin=subprocess.DEVNULL, timeout=30)


def concurrent(b):
    b.grow(100)
    results = []
    for turn in range(5):
        path = b.batch(101 + 200 * turn, 300 + 200 * turn)
        writes = parallel(8, lambda i: run_cli(b, "import", path))
        ok = [json.loads(w.stdout) for w in writes if w.returncode == 0]
        count = b.cli("privacy", "inventory")["inventory"]["sessions"]
        new = sum(w["imported_sessions"] for w in ok)
        skips = sum(w["skipped_duplicates"] for w in ok)
        busy = sum(w.returncode != 0 and b"Another Capy maintenance operation" in w.stderr
                   for w in writes)
        retry = b.cli("import", path)
        results.append(len(ok) + busy == 8 and new == 200 and skips == (len(ok) - 1)*200
                       and count == 300 + 200*turn and retry["skipped_duplicates"] == 200)
        log(stage="same_import", turn=turn, success=len(ok), added=new, skipped=skips, total=count,
            busy=busy, skipped_on_retry=retry["skipped_duplicates"])
    out = b.root / "all.jsonl"
    b.cli("export", "--format", "jsonl", "--output", out)
    contents = Counter(json.loads(s)["content"] for s in out.read_text().splitlines())
    expected = Counter(record(i, b.base)["content"] for i in range(1, 1101))
    log(stage="after_import", exact=contents == expected)
    return all(results) and contents == expected


def settings(b):
    # Only count success when the command confirms the exact requested addition.
    results = []
    for kind in ("allow", "deny"):
        field = kind + "_apps"

        def read():
            return set(b.cli("config", kind, "list")[field])

        controls = [f"Serial{i}" for i in range(40)]
        original = read()
        for name in controls:
            b.cli("config", kind, "add", name)
        baseline = original | set(controls)
        saved = read()
        log(stage="serial", kind=kind, missing=len(baseline - saved))
        results.append(baseline <= saved)
        for turn in range(5):
            names = [f"QA{turn}App{i}" for i in range(8)]
            jobs = parallel(8, lambda i: run_cli(b, "config", kind, "add", names[i]))
            ack = set()
            errors = Counter()
            for k, job in zip(names, jobs):
                if job.returncode:
                    errors[job.stderr.decode().split(str(b.root))[0][:90]] += 1
                else:
                    reply = json.loads(job.stdout)
                    if reply["ok"] and k in reply["added"]:
                        ack.add(k)
            saved = read()
            results.append(len(ack) == 8 and ack <= saved and baseline <= saved)
            log(stage="settings", kind=kind, turn=turn, success=len(ack), lost=len(ack - saved),
                kept_original=baseline <= saved, errors=errors)
    return all(results)


async def lifecycle(b):
    b.env["CAPY_BACKUP_PASSWORD"] = secrets.token_hex(24)
    b.base = int(time.time()) - 1001*30
    b.grow(1000)
    path = b.root / "会议 记录.capybak"
    meta = b.cli("backup", "--output", path)
    check(meta["encrypted"] and meta["sessions"] == 1000 and meta["verified"], "backup")
    check(CANARY.encode() not in path.read_bytes(), "backup marker")
    check(path.stat().st_mode & 0o777 == 0o600, "permissions")
    log(stage="archive", rows=1000, encrypted=True, verified=True, permissions="0600")
    async with AsyncExitStack() as stack:
        clients = [await stack.enter_async_context(b.client()) for _ in range(8)]
        for _ in range(20):
            for pause in (True, False):
                check(b.cli("privacy", "pause" if pause else "resume")["mcp_paused"] == pause,
                      "wrong privacy state")
                for kind in ("indexed", "detail", "resume", "timeline"):
                    await asyncio.gather(*(call(kind, 317, pause) for _, call in clients))
        log(stage="access", clients=8, cycles=20, checks=1280)
        for flag in ("--dry-run", "--yes"):
            check(b.cli("clean", "--all", flag)["deleted_sessions"] == 1000, "clean")
            check(b.cli("privacy", "inventory")["inventory"]["sessions"] ==
                  (1000 if flag == "--dry-run" else 0), "post-clean")
            if flag == "--dry-run":
                await asyncio.gather(*(call("indexed", 317) for _, call in clients))
        check(b.cli("privacy", "pause")["mcp_paused"], "not paused")
        for args in (("--dry-run",), ("--merge",)):
            check(b.cli("restore", path, *args)["imported_sessions"] == 1000, "restore failed")
            await asyncio.gather(*(call("indexed", 317, True) for _, call in clients))
        check(b.cli("restore", path, "--merge")["skipped_duplicates"] == 1000, "duplicates")
        check(not b.cli("privacy", "resume")["mcp_paused"], "not resumed")
        # Full restore into the empty library must preserve existing references.
        for kind in ("indexed", "detail"):
            await asyncio.gather(*(call(kind, 317) for _, call in clients))
    out = b.root / "records.jsonl"
    b.cli("export", "--format", "jsonl", "--output", out)
    rows = [json.loads(line) for line in out.read_text().splitlines()]
    expected = [record(i, b.base) for i in range(1, 1001)]
    rows.sort(key=lambda r: r["started_at"])
    for item, original in zip(rows, expected):
        check(all(item[k] == v for k, v in original.items() if k != "id"), "restore mismatch")
    check(len(rows) == 1000, "row count")
    changed_ids = sum(r["id"] != e["id"] for r, e in zip(rows, expected))
    log(stage="clean_restore", restored=1000, verified_excluding_ids=1000, skipped=1000,
        changed_ids=changed_ids)
    check(changed_ids == 0, "full restore changed session IDs")

if __name__ == "__main__":
    terminal_modes()
    terminal_start()
    results = {}
    for test in (workflows, concurrent, settings):
        with tempfile.TemporaryDirectory(prefix="capy-flows-") as tmp:
            results[test.__name__] = test(Bench(Path(tmp)))
    with tempfile.TemporaryDirectory(prefix="capy-cycle-") as tmp:
        asyncio.run(lifecycle(Bench(Path(tmp))))
    log(stage="strict_acceptance", lifecycle=True, **results)
    raise SystemExit(0 if all(results.values()) else 1)
