"""R25 连跌日配对与前低破位。"""

import unittest
from collections import Counter

from audit import daily, summarize, paired


class Risk(unittest.TestCase):
    def test_actual_lower_and_break_are_separate(self):
        bars = [
            dict(prev=x + 1, close=x, low=x, qty=100, lower_qty=0)
            for x in (30, 29, 28, 28, 26, 25)
        ]
        bars[3]["prev"] = bars[2]["close"]
        bars[-2]["lower_qty"] = 40
        rows = daily(bars, [[Counter() for _ in bars]])
        self.assertEqual(len(rows), 5)
        self.assertEqual(
            [
                rows[3][s]
                for s in (
                    "events",
                    "fall",
                    "broken",
                    "lower",
                    "next_lower",
                    "next_broken",
                )
            ],
            [1, 1, 0, 0, 1, 1],
        )
        self.assertEqual(rows[4]["fall"], 0)

    def test_empty_day_retains_open_risk_and_excludes_final_day_buys(self):
        bars = [
            dict(prev=100, close=100, low=100, qty=q, lower_qty=0) for q in (50, 0, 200)
        ]
        rows = daily(
            bars,
            [
                [
                    Counter(buy=q, cost=q * 101, T=q, T_gross=q * 100)
                    for q in (10, 0, 100)
                ]
            ],
        )
        x = summarize(sum(rows, Counter()))
        self.assertEqual(
            (x["events"], x["eligible"], x["no_trade"], x["stale_qty"]), (2, 10, 1, 10)
        )
        self.assertEqual(x["total_pnl"], -10)
        self.assertEqual(x["T_mark_bp"], 0)

    def test_paired_signed_outcomes_and_no_empty_returns(self):
        left = [dict(T=10, sold_bp=10), dict(T=9, sold_bp=None)]
        right = [dict(T=0, sold_bp=-10), dict(T=99, sold_bp=1)]
        self.assertEqual(
            paired(left, right, "T"), dict(less=1, same=0, more=1, missing=0)
        )
        self.assertEqual(
            paired(left, right, "sold_bp"), dict(less=1, same=0, more=0, missing=1)
        )
        with self.assertRaises(ValueError):
            paired(left, right[:1], "T")

    def test_market_value_not_treated_as_exit(self):
        x = summarize(
            Counter(
                next_net=100,
                next_cost=90,
                mark=50,
                open_cost=80,
                eligible=30,
                next_sold=10,
                T=30,
            )
        )
        self.assertEqual((x["total_pnl"], x["sold_pnl"], x["open_pnl"]), (-20, 10, -30))
        self.assertAlmostEqual(x["sold_pct"], 100 / 3)
        self.assertEqual(x["total_bp"], -20 * 10000 / 170)
        self.assertIsNone(summarize(Counter())["sold_pct"])

    def test_daily_combination_keeps_small_negative_net_proceeds(self):
        from audit import aggregate

        self.assertEqual(
            aggregate([Counter(next_net=-5), Counter(next_net=2)])["next_net"], -3
        )
