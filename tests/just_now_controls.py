"""Offline controls for the extended suite. No model, client login or live capture.

Supply a deliberate tool selection to separate a routing miss from a retrieval
miss. Exit nonzero on unexpected evidence. Never send the oracle to a model.
"""

import argparse
import json
import subprocess
import tempfile
from datetime import date, timedelta
from pathlib import Path

from just_now_extended import CARDS, rows
from just_now_pilot import prepare


def controls():
    yesterday = (date.today() - timedelta(days=1)).isoformat()
    return {
        13: [dict(target_kind="decision")],
        14: [{}],
        15: [dict(app="WeChat", topic="松果项目")],
        16: [dict(target_kind="error")],
        17: [dict(target_kind="article")],
        18: [dict(topic="maple")],
        19: [{}],
        20: [dict(target_kind="article"), dict(session_id=2)],
        21: [dict(app="Feishu", date=yesterday)],
        22: [dict(target_kind="error", time_range="5m")],
        24: [{}],
        25: [dict(topic="光照")],
        26: [dict(topic="离线模式"), dict(topic="归档模式")],
    }


def call(base, env, params):
    def message(i, method, payload):
        return (
            json.dumps(dict(jsonrpc="2.0", id=i, method=method, params=payload)) + "\n"
        )

    wire = message(
        1,
        "initialize",
        dict(
            protocolVersion="2025-11-25",
            clientInfo=dict(name="codex-mcp-client", version="1"),
            capabilities={},
        ),
    )
    for i, args in enumerate(params, 2):
        if "session_id" in args:
            tool = "read_session"
        elif "date" in args or "query" in args:
            tool = "query_sessions"
        else:
            tool = "resume_context"
            args = {"time_range": "15m", **args}
        wire += message(i, "tools/call", dict(name=tool, arguments=args))
    output = subprocess.run(
        base + ["mcp"],
        env=env,
        input=wire,
        capture_output=True,
        text=True,
        check=True,
        timeout=20,
    )
    replies = [json.loads(line) for line in output.stdout.splitlines()]
    assert len(replies) == 1 + len(params)
    assert all(not x["result"]["isError"] for x in replies[1:])
    audit = json.loads(
        subprocess.check_output(base + ["audit", "--json"], env=env, timeout=10)
    )
    assert len(audit) == len(params)
    return list(reversed(audit))


def check(n, entries):
    assert len(entries) == len(CARDS[n].targets)
    for entry, target in zip(entries, CARDS[n].targets):
        received = [(r["session_id"], r["kind"]) for r in entry["returned"] or []]
        if n == 22:
            assert entry["status"] == "not_found" and not received
        elif target is None:
            assert entry["status"] == "ambiguous" and sorted(received) == [
                (1, "candidate"),
                (2, "candidate"),
            ]
        else:
            assert any(
                i == target and k not in ("reference", "candidate", "metadata")
                for i, k in received
            )
            # A hold should not advertise the superseded proposal's ID.
            assert all(i == target for i, _ in received)


# Compare argument choices on identical synthetic data. These probes never
# drive live clients. Do not use an app-wide fallback on personal history.
def compare():
    yesterday = (date.today() - timedelta(days=1)).isoformat()
    return {
        13: [dict(topic="重试", target_kind="decision"), dict(target_kind="decision")],
        14: [dict(topic="工作群"), {}, dict(app="Feishu")],
        15: [dict(app="WeChat", topic="松果"), dict(app="WeChat")],
        18: [
            dict(topic="maple"),
            dict(app="ChatGPT", topic="maple"),
            dict(topic="maple · retry.py"),
        ],
        19: [dict(target_kind="decision"), {}, dict(app="ChatGPT")],
        21: [dict(app=app, date=yesterday, query="月报") for app in ("飞书", "Feishu")],
        22: [
            dict(target_kind="error", time_range="5m"),
            dict(app="Terminal", time_range="5m"),
        ],
        26: [
            dict(topic="离线模式"),
            dict(topic="归档模式"),
            dict(query="离线模式", time_range="15m"),
            dict(query="归档模式", time_range="15m"),
        ],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--compare",
        action="store_true",
        help="Print alternate routing observations without grading",
    )
    args = parser.parse_args()
    tests = controls()
    # T23 requires the model to avoid making any call.
    assert set(tests) == set(CARDS) - {23}
    if args.compare:
        tests = compare()
    assert len(list(rows())) == 2 * len(CARDS)
    failures = []
    for n, params in tests.items():
        with tempfile.TemporaryDirectory() as d:
            _, env, base = prepare(Path(d).resolve(), n, False, use_login=False)
            entries = call(base, env, params)
            if args.compare:
                for request, entry in zip(params, entries):
                    print(
                        f"T{n}",
                        request,
                        entry["status"],
                        [(r["session_id"], r["kind"]) for r in entry["returned"] or []],
                    )
                continue
            print(
                f"T{n}",
                [
                    (
                        e["status"],
                        [(r["session_id"], r["kind"]) for r in e["returned"] or []],
                    )
                    for e in entries
                ],
            )
            try:
                check(n, entries)
            except AssertionError:
                failures.append(n)
    if failures:
        raise SystemExit(f"Unresolved control cases: {failures}")
