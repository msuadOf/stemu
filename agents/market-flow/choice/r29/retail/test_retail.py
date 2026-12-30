"""大散户逐拍诊断的边界与互斥口径。"""

import unittest
from retail import Decision, classify, rank, classify_window, status


def decision(
    stock=0,
    reason="PersonalAnalysis",
    desired=500,
    exe=500,
    active=0,
    cancel=0,
    intents=0,
    quote="none",
):
    return Decision.read(
        [
            str(stock),
            "Add" if desired > 0 else "Hold",
            reason,
            str(desired),
            str(exe),
            "10000",
            str(active),
            str(cancel),
            str(intents),
            quote,
            "300",
            "0",
            "-4",
            "X",
            "I",
        ]
    )


class RetailTest(unittest.TestCase):
    def test_cash_rank_by_id(self):
        self.assertEqual(rank({5: (60, 3), 2: (70, 1), 3: (70, 2)}, 3, 2), [2, 3])
        with self.assertRaises(ValueError):
            rank({5: (60, 1), 2: (70, 3), 3: (70, 2)}, 3, 2)

    def test_lost_schedule_cannot_be_interpreted_as_wait(self):
        with self.assertRaises(ValueError):
            status(15, 15, None, None)
        self.assertEqual(status(15, 16, None, None), "not_due")
        self.assertEqual(status(15, 15, False, None), "attention_skip")
        with self.assertRaises(ValueError):
            status(15, 16, False, None)

    def test_attention_and_decision_must_agree(self):
        with self.assertRaises(ValueError):
            status(15, 15, True, None)
        with self.assertRaises(ValueError):
            status(15, 14, False, decision())

    def test_choice_uses_actual_target_not_score(self):
        d = decision(1, "PositionRisk", 0, 0)
        self.assertEqual(classify(d, 0, 0), "other")
        self.assertEqual(classify(d, 1, 0), "wait")
        self.assertEqual(
            d.scores, ("positive", "flat", "negative", "absent", "insufficient")
        )

    def test_pending_priority(self):
        self.assertEqual(
            classify(decision(active=1, cancel=1, quote="floor"), 0, 0), "cancel"
        )
        self.assertEqual(classify(decision(active=1), 0, 0), "keep")
        with self.assertRaises(ValueError):
            decision(cancel=1)

    def test_ineligible_and_natural_wait(self):
        self.assertEqual(classify(decision(exe=0), 0, 0), "ineligible")
        self.assertEqual(classify(decision(desired=-100, exe=-100), 0, 0), "sell")
        self.assertEqual(classify(decision(desired=0, exe=0), 0, 0), "wait")

    def test_price_and_cash_are_distinct(self):
        for reason in ("cross", "floor", "ceiling", "lot", "funds"):
            self.assertEqual(classify(decision(quote=reason), 0, 0), reason)
        with self.assertRaises(ValueError):
            classify(decision(), 0, 0)

    def test_two_buys_same_decision(self):
        d = decision(intents=2)
        self.assertEqual(classify(d, 0, 0), "intent_only")
        self.assertEqual(classify(d, 0, 1), "submitted")
        self.assertEqual(classify(d, 0, 2), "submitted")
        with self.assertRaises(ValueError):
            classify(d, 0, 3)

    def test_window_counts_buy_submissions_all_accounts(self):
        self.assertIsNone(classify_window("", 0, True, 0, 0))
        self.assertIsNone(classify_window("124", 0, False, 0, 0))
        self.assertIsNone(classify_window("", 100, False, 0, 0))
        self.assertEqual(classify_window("", 0, False, 0, 0), "upstream")
        self.assertEqual(classify_window("", 0, False, 1, 0), "learn")
        self.assertEqual(classify_window("", 0, False, 1, 80), "budget")


class CounterfactualTest(unittest.TestCase):
    def test_only_match_same_day_and_stock(self):
        from retail import matched

        # 前后均有记录的交易日才有可比样本。按股日配平后再求均值。
        a, b = matched(
            {
                (16, 0): "upstream",
                (17, 0): "upstream",
                (18, 0): "learn",
                (271, 0): "upstream",
                (17, 1): "upstream",
            },
            {
                (16, 0): 1,
                (17, 0): 2,
                (18, 0): 4,
                (19, 0): 3,
                (271, 0): 4,
                (272, 1): 3,
                (17, 1): 0,
            },
        )
        self.assertEqual(a, [(16, 0), (17, 0)])
        self.assertEqual(b, [(19, 0)])

    def test_whole_day_illiquidity_stays_unmatched(self):
        from retail import matched

        self.assertEqual(
            matched({(16, 0): "upstream"}, {(16, 0): 1, (17, 1): 2}), ([], [])
        )
