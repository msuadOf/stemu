"""按主动方向和真实订单号识别重报影响，不用价格猜测。"""

import unittest
from jump import jumps


def trade(tick=16, price=1000, side="B", bid=100, ask=101):
    return (tick, side, "P", "R", 100, 505, 51, tick, tick, price, bid, ask)


class JumpTests(unittest.TestCase):
    def test_break_and_threshold(self):
        self.assertEqual(jumps([trade(135), trade(136, 1300)], set()), [])
        self.assertEqual(jumps([trade(), trade(17, 1009)], set()), [])
        self.assertEqual(jumps([trade(10, 1100, "A"), trade()], set()), [])
        [r] = jumps([trade(), trade(30, 990, "S", 102, 103)], {103})
        self.assertEqual(
            (r["aggressor"], r["direct"], r["touch"], r["gap"], r["move"]),
            (51, 1, 1, 14, "down"),
        )

    def test_counterparty_and_previous_leg(self):
        rows = [trade(), trade(16, 1100, "B", 102, 103)]
        for oid in [100, 101, 103]:
            [r] = jumps(rows, {oid})
            self.assertEqual((r["direct"], r["touch"], r["sweep"]), (0, 1, 0))
        [r] = jumps(rows, {102})
        self.assertEqual((r["direct"], r["touch"], r["aggressor"]), (1, 1, 505))

    def test_sweep(self):
        [r] = jumps([trade(), trade(16, 1020, "B", 100, 105)], set())
        self.assertEqual((r["sweep"], r["gap"], r["move"]), (1, 0, "up"))

    def test_no_accidental_self_trade(self):
        x = list(trade())
        x[6] = x[5]
        with self.assertRaises(ValueError):
            jumps([x], set())

    def test_static_book(self):
        from jump import same_quotes

        row = {"prior": 2516, "price": 2542, "turn": 1}
        book = ("2516", "2542")
        self.assertTrue(same_quotes(row, book, book))
        self.assertFalse(same_quotes(row, ("2515", "2542"), book))
        self.assertFalse(same_quotes(row, (None, "2542"), (None, "2542")))
        self.assertFalse(same_quotes(dict(row, turn=0), book, book))

    def test_low_price_one_cent(self):
        [r] = jumps([trade(price=53), trade(17, 54, "B", 102, 103)], set())
        self.assertEqual(r["cent"], 1)
        [r] = jumps([trade(price=1000), trade(17, 1010, "B", 102, 103)], set())
        self.assertEqual(r["cent"], 0)
