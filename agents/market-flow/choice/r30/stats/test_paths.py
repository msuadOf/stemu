"""验证主动委托、跨档、静默期与配对敏感度的口径。"""

from collections import Counter
import unittest

from paths import motion, liquidity, paired


def fill(tick=16, side="B", bo=5, so=1, p=100, buy=1, sell=2):
    return (tick, side, "T", "P", 100, buy, sell, tick, tick, p, bo, so)


def ticks():
    return [(t, 100, 102, 100, 100, 0) for t in range(16, 253)]


class Trades(unittest.TestCase):
    def test_aggressor_split(self):
        # 同价成交两次、随后跨到第二档，再以被动方成交，不应拆成四次扫盘。
        r = motion([fill(), fill(so=2), fill(so=3, p=101), fill(so=4, p=101, side="S")])
        self.assertEqual(
            (r["active"], r["sweeps"], r["levels_max"], r["sweep_qty"]), (2, 1, 2, 300)
        )
        self.assertEqual((r["B_T"], r["S_P"], r["S_T"]), (1, 1, 0))
        self.assertEqual((r["jump100"], r["pairs"]), (1, 3))

    def test_multiple_orders_same_level(self):
        r = motion([fill(), fill(bo=6), fill(bo=7)])
        self.assertEqual((r["active"], r["sweeps"]), (3, 0))

    def test_calls_and_self(self):
        r = motion(
            [
                fill(tick=10, side="A"),
                fill(buy=2),
                fill(tick=255, side="A", buy=3, sell=3),
            ]
        )
        self.assertEqual((r["active"], r["own"], r["pairs"]), (0, 200, 0))

    def test_lunch_and_unprinted_minutes(self):
        r = motion([fill(16), fill(135, p=101, bo=6), fill(136, p=200, bo=7)])
        self.assertEqual((r["jump100"], r["pairs"]), (1, 1))
        self.assertEqual(r["jump_max_bp"], 100)

    def test_sell_down(self):
        r = motion([fill(side="S", p=10000), fill(side="S", p=9900, bo=8)])
        self.assertEqual((r["sweep100"], r["sweeps"], r["spread_max_bp"]), (1, 1, 100))

    def test_corrupt_trade(self):
        for rows in (
            [fill(side="S"), fill(side="S", p=110)],
            [fill(), fill(so=2, buy=3)],
            [fill(), fill(tick=17)],
            [fill(tick=10)],
            [fill(side="A")],
            [fill(tick=2, side="A")],
            [fill(p=0)],
        ):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                motion(rows)


class Liquidity(unittest.TestCase):
    def test_half_gap(self):
        t = ticks()
        for i in range(90, 150):
            t[i] = (i + 16, 100, 101, 0, 0, 0)
        r = liquidity(t)
        self.assertEqual((r["silent60"], r["penny60"], r["one"]), (0, 0, 60))

    def test_bid_gap_trade_not_frozen(self):
        t = ticks()
        for i in range(60):
            t[i] = (i + 16, None, 101, 0, 0, 0)
        t[2] = (18, None, 101, 500, 0, 500)
        r = liquidity(t)
        self.assertEqual(
            (r["bid60"], r["frozen60"], r["starts15"], r["traded15"], r["rebid15"]),
            (1, 0, 1, 1, 0),
        )

    def test_quiet_penny(self):
        t = ticks()
        for i in range(60):
            t[i] = (i + 16, 100, 101, 0, 0, 0)
        r = liquidity(t)
        self.assertEqual(
            (r["silent60"], r["penny60"], r["quoted60"], r["frozen60"]), (1, 1, 1, 0)
        )
        self.assertEqual(
            (r["one_windows"], r["one_trade1"], r["one_trade15"]), (60, 1, 15)
        )

    def test_invalid(self):
        t = ticks()
        t[0] = (16, 100, 100, 0, 0, 0)
        with self.assertRaises(ValueError):
            liquidity(t)
        with self.assertRaises(ValueError):
            liquidity(ticks()[:-1])


class Compare(unittest.TestCase):
    def test_single_seed_dominates(self):
        d = {7: 10, 13: -30, 42: 30, 89: 100}
        r = paired(d)
        self.assertEqual((r["less"], r["more"], r["median_delta"]), (1, 3, 20))
        self.assertEqual(
            (r["min_seed"], r["max_seed"], r["without_max"], r["without_min"]),
            (13, 89, 10, 140),
        )

    def test_no_pairs(self):
        with self.assertRaises(ValueError):
            paired(Counter())


class Breadth(unittest.TestCase):
    def test_one_aggressor(self):
        r = motion([fill(), fill(side="S", buy=3, sell=1, bo=4, so=8)])
        self.assertEqual((r["two_owners"], r["one_owner"]), (0, 1))

    def test_three_aggressors(self):
        r = motion(
            [
                fill(),
                fill(side="S", buy=3, sell=1, bo=4, so=8),
                fill(side="S", buy=3, sell=2, bo=4, so=9),
            ]
        )
        self.assertEqual((r["two_owners"], r["one_owner"]), (1, 0))

    def test_no_both_or_self(self):
        r = motion(
            [
                fill(),
                fill(side="S", buy=3, sell=3, bo=4, so=8),
                fill(tick=17, side="S", so=9),
            ]
        )
        self.assertEqual((r["two_owners"], r["one_owner"]), (0, 0))
