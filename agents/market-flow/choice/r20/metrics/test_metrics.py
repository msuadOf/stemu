"""R20 资金与分时统计。所有金额以分计。"""

import unittest
from collections import Counter

from metrics import book, cv, efficiency, opening, read_ledger, summary, measure


class LedgerTests(unittest.TestCase):
    def test_nets_by_owner_before_peak_and_only_then_combines_stocks(self):
        fills = {
            (1, 501, 0): Counter(buy=10, cost=100),
            (1, 501, 1): Counter(sell=10, proceeds=70),
            (1, 502, 1): Counter(buy=10, cost=100),
            (2, 502, 1): Counter(sell=10, proceeds=90),
            (2, 501, 0): Counter(buy=3, cost=25),
        }
        r = book(fills, {(501, 0): 0, (501, 1): 10, (502, 1): 0}, 2)
        self.assertEqual(
            (r["all"]["peak"], r[0]["peak"], r[1]["peak"]), (130, 125, 100)
        )

    def test_partial_lots_oldest_first_no_same_day_release(self):
        rows = {
            (1, 501, 0): Counter(buy=3, cost=11, sell=9, proceeds=16),
            (2, 501, 0): Counter(buy=2, cost=14, sell=1, proceeds=8),
            (3, 501, 0): Counter(sell=3, proceeds=15),
        }
        a = book(rows, {(501, 0): 9}, 3)["all"]
        self.assertEqual((a["next_sold"], a["next_cost"], a["next_net"]), (2, 11, 13))
        self.assertEqual((a["buy"], a["released"], a["end"]), (5, 4, 1))
        self.assertEqual((a["cost"], a["basis"], a["reserve"]), (25, 18, 7))
        # 第 2 日开盘 3 股，第 3 日开盘为前日余股 2 加新买 2。
        self.assertEqual((a["eligible"], a["available"]), (3 + 2, 3 + (3 - 1 + 2)))
        self.assertEqual(efficiency(a, 2, 100, 3)["next_pct"], 40)

    def test_never_sell_a_purchase_frozen_today(self):
        with self.assertRaisesRegex(ValueError, "隔夜"):
            book(
                {(1, 501, 0): Counter(buy=4, cost=20, sell=4, proceeds=25)},
                {(501, 0): 0},
                2,
            )

    def test_no_last_day_purchase_in_next_day_denominator(self):
        a = book({(2, 501, 0): Counter(buy=1, cost=10)}, {(501, 0): 5}, 2)["all"]
        ratios = efficiency(a, 0, 0, 2)
        for k in ("wan_min", "yuan_bp", "turns", "next_pct", "next_return_bp"):
            self.assertIsNone(ratios[k])
        self.assertEqual(ratios["unsold_pct"], 100)

    def test_peak_cost_units(self):
        ratios = efficiency(Counter(peak=4_000_000), 2, 200, 25)
        self.assertEqual(ratios["wan_min"], 2)
        self.assertEqual(ratios["yuan_bp"], 200)

    def test_mixed_sell_uses_only_proportional_net_for_yesterday(self):
        a = book(
            {
                (1, 501, 0): Counter(buy=2, cost=14),
                (2, 501, 0): Counter(sell=3, proceeds=23),
            },
            {(501, 0): 1},
            2,
        )["all"]
        self.assertEqual((a["next_sold"], a["next_net"]), (2, 15))

    def test_rejects_repeated_ledger_line(self):
        line = b"L,1,501,0,0,25,250,1\n"
        with self.assertRaisesRegex(ValueError, "重复"):
            read_ledger([line, line], {(1, 0): dict(low=9, high=10, qty=100)}, 1)


class MarketTests(unittest.TestCase):
    def test_cv_uses_population_including_inactive_stocks(self):
        self.assertEqual(cv([0, 0, 0, 0, 100]), 2)
        self.assertIsNone(cv([0, 0]))
        self.assertIsNone(cv([100]))

    @staticmethod
    def bars():
        bars = [(t, None, 0, 0, None, None, 0, 0, 0) for t in range(1, 256)]
        bars[9] = (10, 1001, 100, 100100, None, None, 0, 0, 0)
        bars[15] = (16, 1000, 200, 200000, None, None, 0, 100, 100)
        bars[16] = (17, 1004, 100, 100400, None, None, 0, 100, 0)
        bars[-1] = (255, 997, 100, 99700, None, None, 0, 0, 0)
        return bars

    def test_quiet_open_does_not_take_closing_auction_as_end_price(self):
        bars = self.bars()
        counts = opening(bars, 1000, measure(bars))
        self.assertEqual(
            (counts["calm"], counts["calm_buy"], counts["calm_up"]), (1, 1, 1)
        )
        self.assertEqual(opening(bars, 999, measure(bars))["calm"], 0)
        bars[9] = (10, None, 0, 0, None, None, 0, 0, 0)
        self.assertEqual(opening(bars, 1000, measure(bars))["calm"], 0)

    def test_crossing_inside_continuous_window_and_limit_trade_counts(self):
        bars = self.bars()
        stats = measure(bars)
        stats.update(
            code="600610", prev=1000, upper_qty=0, lower_qty=100, float=1_000_000
        )
        stats.update(opening(bars, 1000, stats))
        row = summary([stats], Counter(), 25)
        self.assertEqual(
            (row["zero"], row["two"], row["cross"], row["flat60"], row["silent60"]),
            (235, 1, 1, 1, 1),
        )
        self.assertEqual((row["upper"], row["lower"]), (0, 1))
        self.assertEqual(row["bp"], 5)


class PairTests(unittest.TestCase):
    def test_count_missing_instead_of_wins_when_no_next_day_sales(self):
        from metrics import comparison

        group = [
            dict(arm=16, code="all", seed=7, next_return_bp=None),
            dict(arm=17, code="all", seed=7, next_return_bp=10),
            dict(arm=16, code="all", seed=8, next_return_bp=-1),
            dict(arm=17, code="all", seed=8, next_return_bp=10),
        ]
        row = comparison(group, 16, 17, "all", ["next_return_bp"])
        self.assertEqual(row["next_return_bp_more"], 1)
        self.assertEqual(row["next_return_bp_missing"], 1)

    def test_nonpaired_seeds_rejected(self):
        from metrics import comparison

        group = [
            dict(arm=16, code="all", seed=7, x=2),
            dict(arm=17, code="all", seed=8, x=6),
        ]
        with self.assertRaisesRegex(ValueError, "配对"):
            comparison(group, 16, 17, "all", ["x"])


class LogTests(unittest.TestCase):
    def test_incomplete_receipt_day_and_direction_mismatch_are_rejected(self):
        bars = {
            (1, i): dict(
                prev=10, float=1000000, date="2030-01-02", code=c, two=0, buy=0, sell=0
            )
            for i, c in enumerate(("000812", "002156", "300260", "600101", "600610"))
        }
        names = [
            f"I,1,{r['code']},{i},Inst,{owner},10,1000000,100,5000,,\n".encode()
            for (_, i), r in bars.items()
            for owner in range(501, 526)
        ]
        with self.assertRaisesRegex(ValueError, "缺少收盘"):
            read_ledger(names, bars, 1)
        with self.assertRaisesRegex(ValueError, "成交方向"):
            read_ledger([*names, b"A,2030-01-02,600610,1,0,15,10,0\n"], bars, 1)
        closes = [
            f"A,2030-01-02,{r['code']},0,0,237,0,0\n".encode() for r in bars.values()
        ]
        totals, _ = read_ledger([*names, *closes], bars, 1)
        self.assertEqual(totals["all"]["peak"], 0)


class GradualTests(unittest.TestCase):
    def test_persistent_flow_distinguishes_slow_drift_from_one_jump(self):
        from metrics import drift

        def run(prices, flow):
            rows = [(i, None, 0, 0, None, None, 0, 0, 0) for i in range(1, 256)]
            for i, price, direction in zip((16, 21, 26), prices, flow):
                rows[i - 1] = (
                    i,
                    price,
                    100,
                    100 * price,
                    None,
                    None,
                    0,
                    100 if direction > 0 else 0,
                    100 if direction < 0 else 0,
                )
            return drift(rows, 1000)

        self.assertEqual(run([1000, 1001, 1002], [1] * 3), (1, 1, 0, 0))
        self.assertEqual(run([1002] * 3, [1] * 3), (1, 0, 0, 0))
        self.assertEqual(run([1000, 999, 998], [-1] * 3), (0, 0, 1, 1))
        self.assertEqual(run([999, 998, 997], [-1, 0, -1]), (0, 0, 0, 0))


class ReboundTests(unittest.TestCase):
    @staticmethod
    def series(changes, code="600610"):
        return [
            dict(
                day=day,
                date=str(day),
                code=code,
                qty=0 if x is None else 123,
                prev=1000,
                close=1000 + (x or 0),
                buy=40,
                sell=83,
                inst_buy=60,
                inst_sell=55,
            )
            for day, x in enumerate(changes, 1)
        ]

    def test_strict_declines_overlapping_streak_and_zero_volume_break(self):
        from metrics import after_falls, support

        series = self.series([-1, -1, -1, -1, 2, -1, -1, -1, None, -1, -1, 3])
        events = after_falls(series)
        self.assertEqual([r["day"] for r in events.values()], [4, 5, 9])
        events["600610", "9"].update(buy=0, sell=0, inst_buy=0, inst_sell=0)
        r = support(list(events.values()))
        self.assertEqual(
            [
                r[k]
                for k in (
                    "events",
                    "up",
                    "down",
                    "no_trade",
                    "net",
                    "active_buy",
                    "active_sell",
                )
            ],
            [3, 1, 1, 1, 10, 80, 166],
        )
        self.assertAlmostEqual(r["up_pct"], 100 / 3)
        self.assertAlmostEqual(r["inst_buy_mean"], 40)
        self.assertIsNone(support([])["up_pct"])

    def test_common_dates_and_no_cross_stock_streak(self):
        from metrics import after_falls, support_pairs

        series = self.series([-1, -1, -1, -1, 2]) + self.series(
            [-1, -1, 3, 0, 0], "000812"
        )
        old = after_falls(series)
        new = after_falls(self.series([-1, -1, -1, 1, 2]))
        before, after = support_pairs(old, new, "all", "common")
        self.assertEqual((before["events"], before["down"], after["up"]), (1, 1, 1))
        self.assertEqual(support_pairs(old, new, "all", "own")[0]["events"], 2)
        self.assertEqual(support_pairs(old, new, "000812", "own")[0]["events"], 0)

    def test_ledger_roles_are_distinct_from_market_direction(self):
        bars = {
            (1, i): dict(
                prev=10,
                low=10,
                high=10,
                qty=100,
                float=1000,
                date="2030-01-02",
                code=c,
                two=0,
                buy=0,
                sell=100,
            )
            for i, c in enumerate(("000812", "002156", "300260", "600101", "600610"))
        }
        names = [
            f"I,1,{r['code']},{i},Inst,{owner},10,1000,100,5000,,\n".encode()
            for (_, i), r in bars.items()
            for owner in range(501, 526)
        ]
        closes = [
            f"A,2030-01-02,{r['code']},0,0,237,0,100\n".encode() for r in bars.values()
        ]
        read_ledger([*names, *closes, b"L,1,501,0,0,100,1000,1\n"], bars, 1)
        self.assertEqual((bars[1, 0]["inst_buy"], bars[1, 0]["inst_sell"]), (100, 0))
        self.assertEqual(bars[1, 1]["inst_buy"], 0)


class FullDayTests(unittest.TestCase):
    def test_longest_streak_cannot_cross_stock_or_seed(self):
        from metrics import day_stats

        series = ReboundTests.series
        rows = []
        for seed, seq in ((7, [1, -1, -1]), (8, [-1, -1, 1])):
            for code in ("600610", "600101"):
                rows.extend(
                    dict(r, seed=seed, high=1005, low=995) for r in series(seq, code)
                )
        s = day_stats(rows)
        self.assertEqual((s["up"], s["down"], s["longest_down"]), (4, 8, 2))
        self.assertEqual(
            (s["inst_sell"], s["active_buy"], s["active_sell"]), (660, 480, 996)
        )
        self.assertEqual(s["amplitude_p50_bp"], 100)
