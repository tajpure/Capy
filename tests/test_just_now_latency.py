"""Offline checks for the direct-task timing report."""

import unittest

from just_now_extended import CARDS, rows
from just_now_latency import paired_report, summary


def call(start, end, records):
    return dict(start_ms=start, end_ms=end, records=records)


def trial(seq, calls, hit, case="T13"):
    return dict(
        case=case, seq=seq, verdict="通过", turns=[dict(calls=calls, hit_ms=hit)]
    )


class TimingTests(unittest.TestCase):
    def test_empty_retry_and_in_flight_are_not_post_hit_queries(self):
        hit = [[1, "primary"]]
        calls = [
            call(100, 110, []),
            call(1800, 2000, hit),
            call(1900, 2100, hit),
            call(2300, 2310, []),
        ]
        # Completion order need not be start order.
        result = summary(
            [
                trial(1, calls, 2000),
                trial(2, [call(10, 2200, hit), call(20, 70, [])], 2200),
            ]
        )
        self.assertEqual(result["post_hit_trials"], [1])
        self.assertEqual(result["post_hit_calls"], 1)
        self.assertEqual(result["first_hits"], 1)
        self.assertEqual(result["first_hit_ms"], 2100)
        self.assertEqual(result["hits_by_2s"], 1)

    def test_misses_stay_in_denominator_and_corrections_are_separate(self):
        correction = trial(27, [call(50, 60, [[1, "primary"]])], 60, "T26")
        correction["turns"].append(
            dict(calls=[call(40, 50, [[2, "primary"]])], hit_ms=50)
        )
        result = summary(
            [trial(1, [], None), trial(2, [call(25, 31, [])], None), correction]
        )
        self.assertEqual(result["direct"], 2)
        self.assertEqual(result["queried"], 1)
        self.assertEqual(result["hits_by_2s"], 0)
        self.assertIsNone(result["first_hit_ms"])
        self.assertEqual(result["post_hit_calls"], 0)


def dispatch_sample():
    items = []
    for seq, case, mode, _ in rows("dispatch"):
        config, arm = mode.split("/")
        target = CARDS[int(case[1:])].targets[0]
        ms = 1900 if arm == "early" else 3000
        item = trial(int(seq), [call(ms - 10, ms, [[target, "primary"]])], ms, case)
        item.update(skill=config == "MCP+Skill", arm=arm)
        items.append(item)
    return items


class DispatchTests(unittest.TestCase):
    def test_only_schedule_changes_within_pairs(self):
        pairs = list(rows("dispatch"))
        counts = {}
        for a, b in zip(pairs[::2], pairs[1::2]):
            self.assertEqual((a[1], a[3]), (b[1], b[3]))
            mode, first = a[2].split("/")
            other_mode, second = b[2].split("/")
            self.assertEqual(mode, other_mode)
            self.assertEqual({first, second}, {"early", "default"})
            if CARDS[int(a[1][1:])].action in ("实现", "回答"):
                counts[mode, first] = counts.get((mode, first), 0) + 1
        self.assertEqual(sorted(counts.values()), [2, 2, 2, 2])

    def test_paired_delta_excludes_misses_without_hiding_them(self):
        items = dispatch_sample()
        missed = next(s for s in items if s["case"] == "T13" and s["arm"] == "early")
        missed["turns"] = [dict(hit_ms=None, calls=[])]
        missed["verdict"] = "失败"
        report = paired_report(items[::-1])
        self.assertEqual(report["paired"]["missing"], ["T13"])
        self.assertEqual(report["paired"]["median_delta_ms"], -1100)
        self.assertEqual(report["paired"]["faster"], 7)
        self.assertEqual(report["early"]["direct"], 8)
        self.assertEqual(report["early"]["hits_by_2s"], 7)
        self.assertEqual(report["default"]["hits_by_2s"], 0)
        self.assertEqual(report["early"]["all_pass"], 13)

    def test_reject_incomplete_duplicate_or_changed_configuration(self):
        items = dispatch_sample()
        with self.assertRaises(ValueError):
            paired_report(items[:-1])
        with self.assertRaises(ValueError):
            paired_report(items[:-1] + [items[0]])
        items[0]["skill"] = not items[0]["skill"]
        with self.assertRaises(ValueError):
            paired_report(items)


if __name__ == "__main__":
    unittest.main()
