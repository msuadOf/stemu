"""剥离真实触发、同计划重报、跨日重报和异户实成。"""

import unittest
from rollup import review_outcome, classify_day


class RollupTests(unittest.TestCase):
    def test_not_a_new_order(self):
        self.assertEqual(review_outcome(dict(action=0)), "observation")
        self.assertEqual(
            review_outcome(
                dict(
                    action=1,
                    t=250,
                    closed=250,
                    reason="Voluntary",
                    requoted="",
                    qty=200,
                    unfilled=200,
                )
            ),
            "no_requote",
        )

    def test_next_day(self):
        row = dict(
            action=1,
            t=250,
            closed=250,
            reason="Voluntary",
            requoted=271,
            new_qty=200,
            aggressive=100,
            passive=100,
            auction=0,
            qty=200,
            unfilled=200,
        )
        self.assertEqual(review_outcome(row), "later_day")
        row["requoted"] = 252
        self.assertEqual(review_outcome(row), "cross")
        row["aggressive"] = 0
        self.assertEqual(review_outcome(row), "posted")
        row["passive"] = 0
        self.assertEqual(review_outcome(row), "miss")

    def test_previous_remaining(self):
        with self.assertRaises(ValueError):
            review_outcome(
                dict(
                    action=1,
                    t=250,
                    closed=250,
                    reason="Voluntary",
                    qty=200,
                    unfilled=199,
                    requoted="",
                )
            )

    def test_pairs(self):
        self.assertEqual(classify_day(0, 0), "both_zero")
        self.assertEqual(classify_day(0, 1), "opened")
        self.assertEqual(classify_day(3, 0), "new_zero")
        self.assertEqual(classify_day(3, 7), "both_traded")
        with self.assertRaises(ValueError):
            classify_day(-1, 0)

    def test_repeated_requote_is_not_multiple_fills(self):
        from rollup import impact

        o = dict(
            seed=42,
            owner=511,
            plan=3,
            t=111,
            qty=500,
            side="Buy",
            action=1,
            closed=111,
            reason="Voluntary",
            unfilled=500,
            order=11,
            requoted=113,
            next_observation=113,
            new_order=13,
            new_qty=500,
            aggressive=0,
            passive=0,
            auction=0,
            levels=0,
            walk=0,
            opens=0,
        )
        q = {
            **o,
            "order": 13,
            "new_order": 14,
            "t": 117,
            "closed": 117,
            "requoted": 118,
            "next_observation": 118,
            "levels": 2,
            "walk": 3,
            "aggressive": 300,
            "opens": 1,
        }
        summary = impact([o, q])
        self.assertEqual(summary["repeated"], 1)
        self.assertEqual(summary["longest_chain"], 2)
        self.assertEqual(summary["opened_buy"], 1)
        self.assertEqual(summary["opened_sell"], 0)
        self.assertEqual(summary["multilevel"], 1)
        self.assertEqual(summary["max_walk"], 3)
        self.assertEqual(summary["next_visit"], 2)
        self.assertEqual(summary["active_shares"], 300)
        with self.assertRaises(ValueError):
            impact([o, q, q])

    def test_control_is_not_cancellation(self):
        from rollup import impact

        self.assertEqual(impact([dict(action=0)])["longest_chain"], 0)
        self.assertEqual(impact([dict(action=0)])["repeated"], 0)
