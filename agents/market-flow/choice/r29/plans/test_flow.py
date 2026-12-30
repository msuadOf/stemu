"""方向计划的候选和实际下单分开判定。"""

import unittest
from flow import reason


class FlowTests(unittest.TestCase):
    def test_plan_masks_new_signal(self):
        self.assertEqual(
            reason("Sell", "active", 1, 5000, 1500, "ready", "", False), "sell_plan"
        )

    def test_pending_blocks_duplicate(self):
        self.assertEqual(
            reason("Buy", "active", 1, 4500, 1500, "ready", "", False), "buy_pending"
        )

    def test_no_valuation(self):
        self.assertEqual(
            reason("none", "-", 0, 4500, 1500, "missing", "", False), "valuation"
        )

    def test_insufficient_information_independent_of_valuation(self):
        self.assertEqual(
            reason("none", "-", 0, "insufficient", 1500, "missing", "", False),
            "insufficient",
        )
        self.assertEqual(
            reason("none", "-", 0, "outside", 1500, "unused", "", False), "outside"
        )

    def test_pause_and_withdraw(self):
        self.assertEqual(
            reason("Buy", "RiskPressure", 1, -350, 1500, "ready", "", False),
            "RiskPressure",
        )
        self.assertEqual(
            reason("Buy", "active", 0, -350, 1500, "ready", "withdraw", False),
            "withdraw",
        )

    def test_threshold_edges(self):
        self.assertEqual(
            reason("none", "-", 0, 1499, 1500, "ready", "", False), "below"
        )
        self.assertEqual(
            reason("none", "-", 0, 1500, 1500, "ready", "", False), "buy_not_open"
        )
        self.assertEqual(
            reason("none", "-", 0, -1500, 1500, "unused", "", False), "sell_signal"
        )

    def test_nonnumeric_score(self):
        with self.assertRaises(ValueError):
            reason("none", "-", 0, "unknown", 1500, "ready", "", False)

    def test_quoted_but_no_order(self):
        self.assertEqual(
            reason(
                "Buy", "active", 0, 4500, 1500, "ready", "OppositeQuoteProbe", False
            ),
            "submit_not_seen",
        )
        self.assertEqual(
            reason("Buy", "active", 0, 4500, 1500, "ready", "OppositeQuoteProbe", True),
            "submitted",
        )
        with self.assertRaises(ValueError):
            reason("Buy", "active", 0, 4500, 1500, "ready", "InsufficientBudget", True)


class MinuteTests(unittest.TestCase):
    def test_no_buyer(self):
        from collections import Counter
        from flow import stage

        self.assertEqual(stage(Counter(not_due=24, skip=1)), "unseen")
        self.assertEqual(
            stage(Counter(not_due=21, sell_plan=4, scored=3)), "no_score_buy"
        )
        self.assertEqual(stage(Counter(score_buy=3, unvalued_buy=3)), "no_ready_buy")
        self.assertEqual(stage(Counter(score_buy=3, ready_buy=2)), "ready_no_plan")

    def test_book_reached(self):
        from collections import Counter
        from flow import stage

        self.assertEqual(
            stage(Counter(buy_plan=3, RiskPressure=1, buy_pending=2)), "buy_prequote"
        )
        self.assertEqual(
            stage(Counter(buy_plan=2, IncompleteBook=1, AdverseSelection=1)),
            "book_wait",
        )
        self.assertEqual(
            stage(Counter(buy_plan=2, IncompleteBook=1, submitted=1)), "sent"
        )

    def test_less_than_one_lot_not_inferred(self):
        from flow import score_features

        row = score_features(
            ("none", "-", 0, 2300, 2000, "missing"), (0, 100, 100), "valuation"
        )
        self.assertEqual(
            (
                row["missing_fund"],
                row["score_buy"],
                row["unvalued_buy"],
                row["ready_buy"],
            ),
            (1, 1, 1, 0),
        )

    def test_bearish_and_floor(self):
        from flow import score_features

        row = score_features(
            ("Buy", "active", 0, -2000, 2000, "unused"), (0, 100, 100), "IncompleteBook"
        )
        self.assertEqual(
            (row["score_sell"], row["incomplete_floor"], row["incomplete_other"]),
            (1, 1, 0),
        )
