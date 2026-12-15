"""Compare complete extended runs using only the redacted JSONL exports."""

import argparse
import json
from pathlib import Path
from statistics import median

from just_now_extended import CARDS, rows


def direct_tasks(samples):
    return [s for s in samples if CARDS[int(s["case"][1:])].action in ("实现", "回答")]


def summary(samples):
    # Only single-turn requests with a known answer. Reading a confirmed
    # candidate or following a user correction is a different interaction.
    direct = direct_tasks(samples)
    turns = [s["turns"][0] for s in direct]
    hits = [t["hit_ms"] for t in turns if t["hit_ms"] is not None]
    first = []
    after = []
    first_hits = 0
    for s, t in zip(direct, turns):
        if any(c["start_ms"] is None for c in t["calls"]):
            raise ValueError("missing MCP start time")
        calls = sorted(t["calls"], key=lambda c: c["start_ms"])
        if calls:
            first.append(calls[0])
        hit = t["hit_ms"]
        if hit is None:
            continue
        target = CARDS[int(s["case"][1:])].targets[0]
        first_hits += calls[0]["end_ms"] == hit and any(
            sid == target and kind not in ("metadata", "candidate", "reference")
            for sid, kind in calls[0]["records"]
        )
        # Exclude calls already in flight when the evidence arrived. At
        # millisecond resolution, require completion later than the hit.
        extra = [c for c in calls if c["start_ms"] >= hit and c["end_ms"] > hit]
        if extra:
            after.append((s["seq"], len(extra)))
    stats = dict(
        direct=len(turns),
        strict_pass=sum(s["verdict"] == "通过" for s in direct),
        queried=len(first),
        first_hits=first_hits,
        hits=len(hits),
        hits_by_2s=sum(h <= 2000 for h in hits),
        first_start_ms=median(c["start_ms"] for c in first) if first else None,
        first_call_ms=median(c["end_ms"] - c["start_ms"] for c in first)
        if first
        else None,
        first_hit_ms=median(hits) if hits else None,
        direct_calls=sum(len(t["calls"]) for t in turns),
        post_hit_calls=sum(count for _, count in after),
        post_hit_trials=[seq for seq, _ in after],
    )
    if first and all("pre_query_commands" in t for t in turns if t["calls"]):
        messages = [
            t["pre_query_message_ms"]
            for t in turns
            if t.get("pre_query_message_ms") is not None
        ]
        stats.update(
            trials_with_prior_command=sum(
                bool(t.get("pre_query_commands")) for t in turns
            ),
            trials_with_prior_message=len(messages),
            first_prior_message_ms=median(messages) if messages else None,
        )
    deltas = [
        t["first_message_delta_ms"]
        for t in turns
        if t.get("first_message_delta_ms") is not None
    ]
    if deltas:
        stats["first_message_delta_ms"] = median(deltas)
        stats["message_samples"] = len(deltas)
    stats["elapsed_ms"] = (
        median(t["elapsed_ms"] for t in turns)
        if turns and all("elapsed_ms" in t for t in turns)
        else None
    )
    return stats


def paired_report(items):
    """Report both denominators, then paired differences on common hits."""
    expected = [(int(seq), case, mode) for seq, case, mode, _ in rows("dispatch")]
    actual = sorted(
        (s["seq"], s["case"], ("MCP+Skill" if s["skill"] else "仅MCP") + "/" + s["arm"])
        for s in items
    )
    if actual != expected:
        raise ValueError("incomplete or mismatched scheduling pairs")
    report = {}
    pairs = {}
    for arm in ("default", "early"):
        group = [s for s in items if s["arm"] == arm]
        report[arm] = dict(
            all_pass=sum(s["verdict"] == "通过" for s in group),
            all_trials=len(group),
            **summary(group),
        )
        for s in direct_tasks(group):
            pairs.setdefault(s["case"], {})[arm] = s["turns"][0]["hit_ms"]
    diff = {
        case: pair["early"] - pair["default"]
        for case, pair in sorted(pairs.items())
        if None not in pair.values()
    }
    report["paired"] = dict(
        early_minus_default_ms=diff,
        median_delta_ms=median(diff.values()) if diff else None,
        faster=sum(d < 0 for d in diff.values()),
        slower=sum(d > 0 for d in diff.values()),
        missing=sorted(pairs.keys() - diff.keys()),
    )
    return report


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("exports", nargs="+", type=Path)
    args = ap.parse_args()
    expected = [(int(seq), case, mode == "MCP+Skill") for seq, case, mode, _ in rows()]
    for path in args.exports:
        items = [json.loads(line) for line in path.read_text().splitlines()]
        if any("arm" in s for s in items):
            if not all("arm" in s for s in items):
                ap.error("mixed scheduling and extended runs")
            print(path)
            print(json.dumps(paired_report(items), indent=2))
            continue
        if sorted((s["seq"], s["case"], s["skill"]) for s in items) != expected:
            ap.error(f"{path} must contain each extended trial exactly once")
        print(path)
        for skill in (False, True, None):
            group = [s for s in items if skill is None or s["skill"] == skill]
            print(json.dumps(dict(skill=skill, **summary(group))))


if __name__ == "__main__":
    main()
