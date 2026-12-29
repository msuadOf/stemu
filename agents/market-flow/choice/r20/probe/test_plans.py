"""计划诊断边界，成交、主动终止与反向必须分开。"""

import unittest
from plans import Snapshot, analyze


def snap(tick, target, filled, held, version, status="Active", side="Buy", plan=7):
    return Snapshot(
        1,
        tick,
        4,
        510,
        "ActiveTrader",
        plan,
        version,
        side,
        target,
        filled,
        max(0, target - filled),
        status,
        held,
    )


class PlanTests(unittest.TestCase):
    def totals(self, *rows):
        return analyze(rows)[0]["all", "all"]

    def test_true_fill_cannot_be_counted_as_review_completion(self):
        a = snap(190, 900, 300, 300, 1)
        self.assertEqual(
            self.totals(a, snap(191, 300, 300, 300, 2, "Completed"))["review_equal"], 1
        )
        self.assertEqual(
            self.totals(a, snap(191, 900, 900, 900, 1, "Completed"))["review_equal"], 0
        )
        self.assertEqual(
            self.totals(a, snap(191, 300, 300, 300, 2, "Completed"))["fill_shares"], 300
        )
        self.assertEqual(
            self.totals(a, snap(191, 200, 300, 300, 2, "Cancelled"))["review_below"], 1
        )
        self.assertEqual(
            self.totals(a, snap(191, 900, 300, 300, 2, "Cancelled"))["review_below"], 0
        )

    def test_duplicate_pattern_requires_matching_inventory_and_revision(self):
        a = snap(194, 41851100, 224100, 359753, 9)
        for held, v, hits in [(384653, 10, 1), (384650, 10, 0), (384653, 9, 0)]:
            b = snap(195, 41826200, 249000, held, v)
            self.assertEqual(self.totals(a, b)["twice_drop"], hits)
        self.assertEqual(
            self.totals(a, snap(195, 41851100, 249000, 384653, 10))["twice_drop"], 0
        )

    def test_reverse_and_expiry_count_only_new_leg(self):
        a = snap(193, 800, 300, 300, 9)
        b = snap(194, 300, 100, 200, 10, side="Sell")
        c = snap(255, 300, 100, 200, 10, "HorizonExpired", "Sell")
        result = analyze([a, b, c])[0]
        self.assertEqual(result["all", "all"]["fill_shares"], 400)
        self.assertEqual(result["ActiveTrader", "Buy"]["reversed"], 1)
        self.assertEqual(result["ActiveTrader", "Sell"]["HorizonExpired"], 1)
        self.assertEqual(result["ActiveTrader", "Sell"]["review_below"], 0)

    def test_negative_or_stale_fill_cannot_pass(self):
        a = snap(193, 800, 300, 300, 9)
        with self.assertRaises(ValueError):
            self.totals(a, snap(194, 800, 200, 200, 10))
        with self.assertRaises(ValueError):
            self.totals(a, a)
