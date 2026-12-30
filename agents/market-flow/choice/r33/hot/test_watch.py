"""只凭本人订单号和真实终结核验自救买单。"""

from unittest import TestCase
from watch import review, origin, settle


class Watch(TestCase):
    def test_same_price(self):
        self.assertEqual(review(10, 1000, 1000), "stay")
        self.assertEqual(review(2, 1000, 1001), "outbid")
        self.assertEqual(review(20, 1000, 0), "expired")
        self.assertEqual(review(1, 1000, 1002), "stay")

    def test_reason(self):
        self.assertTrue(origin("Momentum", 16, 2, 1000, 965, "Buy"))
        for args in [
            ("Momentum", 16, 2, 1000, 970, "Buy"),
            ("Reversal", 16, 2, 1000, 930, "Buy"),
            ("Momentum", 10, 2, 1000, 940, "Buy"),
            ("Momentum", 16, 2, 1000, 930, "Sell"),
            ("Momentum", 16, 1, 1000, 930, "Buy"),
        ]:
            self.assertFalse(origin(*args))

    def test_partial(self):
        a = dict(remaining=1000, qty=1000, filled=0, end=0, reason="")
        settle(a, 2, 400, "Execution")
        self.assertEqual(a["remaining"], 600)
        settle(a, 10, 600, "Voluntary")
        self.assertEqual((a["reason"], a["end"], a["filled"]), ("Voluntary", 10, 400))
        with self.assertRaises(ValueError):
            settle(a, 11, 600, "Voluntary")

    def test_invalid(self):
        for qty, why in [(1, "Voluntary"), (301, "Execution"), (-3, "Execution")]:
            with self.assertRaises(ValueError):
                settle(
                    dict(remaining=300, qty=300, filled=0, end=0, reason=""),
                    3,
                    qty,
                    why,
                )

    def test_reentry(self):
        from watch import confirm

        views = [
            (20, True, 100),
            (21, True, 0),
            (22, True, 0),
            (23, False, 0),
            (24, True, 0),
        ]
        confirm(views, {20}, {24}, {21, 22}, 20, 19)
        with self.assertRaises(ValueError):
            confirm(views, {20}, {22}, {21}, 20, 19)
        with self.assertRaises(ValueError):
            confirm(views, set(), {24}, {21, 22}, 20, 19)
        confirm(views, {20}, {21}, set(), 0, 19, 20)
