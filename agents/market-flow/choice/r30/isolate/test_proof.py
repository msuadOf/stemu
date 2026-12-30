"""原始日志前缀、首张重报与整段后续执行分开度量。"""

import unittest

from proof import unchanged, followup, agreed


class ProofTests(unittest.TestCase):
    def test_before_choice(self):
        self.assertEqual(unchanged(b"X\nC,0\na", b"X\nC,1\nb", b"C,"), 2)
        for left, right in [
            (b"Z\nC,0", b"X\nC,1"),
            (b"aC,0", b"C,1"),
            (b"C,0", b"Y"),
            (b"C,C,", b"C,1"),
        ]:
            with self.assertRaises(ValueError):
                unchanged(left, right, b"C,")

    def test_only_same_execution(self):
        p = dict(day="2", tick="14", account="9", plan="12", side="Sell")
        r = dict(
            source="P",
            day="2",
            tick="16",
            order="120",
            account="9",
            plan="12",
            side="Sell",
            qty="600",
            remaining="100",
            aggressive="300",
        )
        follow = followup(
            [
                dict(r, account="8"),
                dict(r, tick="13"),
                r,
                dict(r, tick="22", order="122", qty="400"),
            ],
            p,
        )
        self.assertEqual(follow["first_qty"], 600)
        self.assertEqual(follow["first_aggressive"], 300)
        self.assertEqual(follow["total"], 800)
        self.assertEqual(follow["active"], 600)
        self.assertEqual(follow["orders"], 2)
        with self.assertRaises(ValueError):
            followup([dict(r, source="T")], p)

    def test_approval_cannot_be_assumed(self):
        self.assertTrue(agreed(dict(result="filled", end="Voluntary")))
        self.assertFalse(agreed(dict(result="not_eligible")))
        with self.assertRaises(ValueError):
            agreed(dict(result="no_requote", end="DayEnd"))

    def test_one_side_and_auction(self):
        from proof import split_volume

        def deal(side, active, call):
            return dict(side=side, aggressive=str(active), auction=str(call))

        self.assertEqual(
            split_volume([deal("Buy", 0, 50), deal("Sell", 300, 50)], 350),
            dict(buy=0, sell=300, auction=50),
        )
        with self.assertRaises(ValueError):
            split_volume([deal("Buy", 0, 100)], 50)
        with self.assertRaises(ValueError):
            split_volume([deal("Sell", 200, 0)], 400)
