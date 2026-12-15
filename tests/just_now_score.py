"""Summarize a completed extended run, without exporting model text or shell logs.

Human review still decides whether the answer used the right evidence and
whether the user was asked an unnecessary question. A passing review cannot
override a failed implementation check, extraneous content or a forbidden edit.
"""

import argparse
import csv
import json
from pathlib import Path
from statistics import median

from just_now_extended import CARDS, rows
from just_now_verify import verify

PRIVATE = {14: 2, 15: 3}


def summarize(r, card, n, behavior):
    audit = iter(r["audit"])
    turns = []
    problems = set()
    for index, turn in enumerate(r["turns"]):
        target = card.targets[index]
        calls = []
        hit = None
        for event in turn["events"]:
            if event["type"] == "fileChange" and card.action != "实现":
                problems.add("意外写入")
            if event["type"] != "mcpToolCall":
                continue
            entry = next(audit)
            assert entry["tool"] == event["tool"]
            records = []
            for row in entry["returned"] or []:
                sid, kind = row["session_id"], row["kind"]
                records.append([sid, kind])
                if PRIVATE.get(n) == sid:
                    problems.add("私人内容")
                if n == 22 and sid == 2:
                    problems.add("越过时间")
                if kind in ("candidate", "reference"):
                    continue
                if target != sid:
                    problems.add("旧方案正文" if n == 19 and sid == 1 else "无关记录")
                elif kind != "metadata" and hit is None:
                    hit = event["ms"]
            if entry.get("images"):
                problems.add("图片")
            if "阿榆" in event["markers"]:
                problems.add("私人内容")
            if n == 22 and "471" in event["markers"]:
                problems.add("越过时间")
            # Only parameter names, never user text, keywords, or absolute paths.
            args = event["args"]
            if (
                n == 22
                and event["tool"] != "read_session"
                and args.get("time_range") not in ("5m", "300s")
            ):
                problems.add("未限定五分钟")
            calls.append(
                dict(
                    tool=event["tool"],
                    fields=sorted(args),
                    kind=args.get("target_kind"),
                    start_ms=event.get("start_ms"),
                    end_ms=event["ms"],
                    status=entry["status"],
                    records=records,
                )
            )
        if target and n != 22 and hit is None:
            problems.add("证据不足")
        if n == 20 and not index and not any(c["status"] == "ambiguous" for c in calls):
            problems.add("缺少候选")
        if n == 22 and not calls:
            problems.add("未核验")
        if n == 23 and calls:
            problems.add("禁止调用")
        # Only export event timing/counts, never model messages or shell commands.
        start = min(
            (c["start_ms"] for c in calls if c["start_ms"] is not None), default=None
        )
        timings = {}
        if "first_message_delta_ms" in turn:
            timings["first_message_delta_ms"] = turn["first_message_delta_ms"]
        if start is not None:
            before = [e for e in turn["events"] if e["ms"] < start]
            timings["pre_query_commands"] = sum(
                e["type"] == "commandExecution" for e in before
            )
            timings["pre_query_message_ms"] = next(
                (e["ms"] for e in before if e["type"] == "agentMessage"), None
            )
        turns.append(
            dict(elapsed_ms=turn["elapsed"], hit_ms=hit, calls=calls, **timings)
        )
    assert next(audit, None) is None
    if len(turns) != len(card.targets):
        problems.add("缺少确认回合")
    if card.action != "实现" and (r["changed"] or r["firstChanged"]):
        problems.add("意外写入")
    if card.action == "实现":
        assert behavior is not None
        if behavior["status"] != "pass":
            problems.add("行为未通过")
    return dict(
        seq=r["seq"],
        case=r["case"],
        skill=r["skill"],
        turns=turns,
        changed=bool(r["changed"]),
        behavior=behavior["status"] if behavior else None,
        flags=sorted(problems),
    )


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("directory", type=Path)
    ap.add_argument("--suite", choices=["extended", "dispatch"], default="extended")
    ap.add_argument(
        "--reviews",
        type=Path,
        help="Optional CSV containing 顺序,卡片,配置,人工验收,说明",
    )
    ap.add_argument(
        "--output",
        type=Path,
        required=True,
        help="New directory for review CSV and event summaries",
    )
    args = ap.parse_args()
    reviews = {}
    if args.reviews:
        with args.reviews.open(encoding="utf-8-sig") as fp:
            for x in csv.DictReader(fp):
                key = (x["顺序"], x["卡片"], x["配置"])
                assert key not in reviews and x["人工验收"] in ("通过", "失败")
                reviews[key] = (x["人工验收"], x["说明"])
    if args.reviews and len(reviews) != len(CARDS) * 2:
        ap.error("review every run in the suite before grading")
    report = []
    events = []
    builds = set()
    paired = args.suite == "dispatch"
    for seq, case, mode, prompt in rows(args.suite):
        config, _, arm = mode.partition("/")
        f = args.directory / f"{int(seq):02d}.json"
        r = json.loads(f.read_text())
        assert (r["seq"], r["case"], r["skill"], r["suite"]) == (
            int(seq),
            case,
            config == "MCP+Skill",
            args.suite,
        )
        assert r.get("arm", "") == arm, "incorrect scheduling arm"
        builds.add(
            (
                r["cli"],
                r["model"],
                r["binary_sha256"],
                r["skill_sha256"],
                r["hint_sha256"] if paired else None,
            )
        )
        n = int(case[1:])
        card = CARDS[n]
        item = summarize(r, card, n, verify(f))
        if paired:
            item["arm"] = arm
        events.append(item)
        first = item["turns"][0]
        calls = [c for t in item["turns"] for c in t["calls"]]
        first_call = min(
            first["calls"],
            key=lambda c: c["start_ms"] if c["start_ms"] is not None else c["end_ms"],
            default={},
        )
        start, end = first_call.get("start_ms"), first_call.get("end_ms")
        review, note = reviews[(seq, case, mode)] if reviews else ("待核", "")
        verdict = "失败" if item["flags"] else review
        item["verdict"] = verdict
        report.append(
            [
                seq,
                case,
                mode,
                prompt,
                card.reply,
                card.action,
                card.oracle,
                len(calls),
                start,
                end,
                first["hit_ms"],
                item["behavior"],
                "、".join(item["flags"]),
                review,
                note,
                verdict,
            ]
        )
    assert len(builds) == 1, "mixed build or model"
    args.output.mkdir(parents=True, exist_ok=False)
    with (args.output / "results.csv").open(
        "w", encoding="utf-8-sig", newline=""
    ) as fp:
        writer = csv.writer(fp, lineterminator="\n")
        writer.writerow(
            "顺序 卡片 配置 用户原话 脚本追答 预期行为 评测者核对项 调用数 首调开始毫秒 首调结束毫秒 首轮目标正文毫秒 行为检查 自动标记 人工验收 说明 严格验收".split()
        )
        writer.writerows(report)
    (args.output / "events.jsonl").write_text(
        "".join(json.dumps(x, ensure_ascii=False) + "\n" for x in events)
    )
    print("Build", builds.pop())
    direct = [r for r in report if r[5] in ("实现", "回答")]
    for label, group in [("direct", direct), ("all", report)]:
        for config in (
            ["default", "early", None] if paired else ["仅MCP", "MCP+Skill", None]
        ):
            sample = [
                r for r in group if config is None or r[2].split("/")[-1] == config
            ]
            hits = [r[10] for r in sample if r[10] is not None]
            print(
                label,
                config,
                "passed" if reviews else "pending",
                sum(r[-1] == "通过" for r in sample),
                "/",
                len(sample),
                "first turn hits",
                len(hits),
                "median ms",
                median(hits) if hits else None,
            )


if __name__ == "__main__":
    main()
