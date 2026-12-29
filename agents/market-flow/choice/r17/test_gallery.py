"""分时、五档和图廊应准确呈现成交与空缺。"""

import unittest
from gallery import levels, frame, sample, window, card, aggregate
from shape import measure


def tape(trades):
    rows = []
    for tick in range(1, 256):
        px, qty = trades.get(tick, (None, 0))
        rows.append(
            (
                tick,
                px,
                qty,
                (px or 0) * qty,
                None,
                None,
                0,
                qty if 16 <= tick <= 252 else 0,
                0,
            )
        )
    return rows


class MetricsTest(unittest.TestCase):
    def test_missing_or_invalid_levels(self):
        self.assertEqual(levels(["99", "7", "", ""], -1, 90, 110), [(99, 7)])
        for fields in [
            ["99", ""],
            ["99", "0"],
            ["", "", "99", "7"],
            ["90", "7", "91", "7"],
            ["89", "7"],
        ]:
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                levels(fields, -1, 90, 110)

    def test_ladder(self):
        book = ([(99 - i, 100) for i in range(5)], [(101 + i, 100) for i in range(5)])
        f = frame(book, 100, 90, 110)
        self.assertEqual(
            (f["full5"], f["ladder5"], f["inner_visible"], f["inner_possible"]),
            (1, 1, 10, 10),
        )
        # 卖五远移但仍然保留五档。
        book[1][4] = (106, 100)
        f = frame(book, 100, 90, 110)
        self.assertEqual((f["full5"], f["ladder5"], f["inner_visible"]), (1, 0, 9))

    def test_limits_and_visible_outer(self):
        f = frame(([(99, 200)], []), 100, 99, 100)
        self.assertEqual((f["inner_visible"], f["inner_possible"]), (1, 1))
        # 买一跟现价重合，买六在五档窗外。
        f = frame(
            ([(100 - i, 100) for i in range(5)], [(101 + i, 500) for i in range(5)]),
            100,
            80,
            120,
        )
        self.assertEqual((f["ladder5"], f["inner_visible"]), (1, 9))

    def test_empty_flat_auction(self):
        b = measure(tape({}))
        self.assertEqual((b["silent"], b["flat"], b["zero"]), (120, 0, 237))
        opening = measure(tape({10: (100, 110)}))
        self.assertEqual((opening["flat"], opening["cont"]), (120, 0))
        with self.assertRaises(ValueError):
            measure(tape({13: (100, 200)}))

    def test_reversal_and_break(self):
        b = measure(
            tape(
                {
                    16: (100, 200),
                    17: (101, 300),
                    18: (100, 100),
                    134: (105, 500),
                    135: (104, 900),
                    136: (105, 700),
                }
            )
        )
        self.assertEqual(
            (b["liquid_zig"], b["liquid_triples"], b["peak5"]), (1, 1, 1400)
        )

    def test_change_set_does_not_count_execution_as_cancel(self):
        before = ([(100, 70), (99, 100)], [])
        after = ([(101, 100), (100, 60)], [(103, 200)])
        self.assertEqual(window(before, after), (2, 1))
        self.assertEqual(window(None, after), (0, 0))

    def test_empty_denominators(self):
        b = measure(tape({}))
        b.update(prev=100, high=100, low=100)
        a = aggregate([b])
        self.assertIsNone(a["liquid_zig_pct"])
        self.assertIsNone(a["gap_bp_p90"])
        self.assertIsNone(a["first_rate"])
        self.assertEqual(a["no_trade"], 1)

    def test_chart_uses_actual_trades(self):
        rows = tape({10: (100, 100), 16: (102, 300), 255: (99, 100)})
        a = card(rows, [([], [])] * 255)
        self.assertEqual(len(a), 239)
        self.assertEqual(a[0]["tick"], 10)
        self.assertEqual(a[1]["vwap"], 101.5)
        self.assertIsNone(a[2]["last"])
        self.assertEqual(a[2]["price"], 102)
        self.assertEqual(a[-1]["vwap"], 101.0)

    def test_empty_chart_before_first_trade(self):
        a = card(tape({}), [([], [])] * 255)
        self.assertTrue(all(p["vwap"] is None and p["price"] is None for p in a))

    def test_reject_unpaired(self):
        with self.assertRaises(ValueError):
            sample([dict(mode="real", seed=7, day=1, code="600610")])


class ProbeTest(unittest.TestCase):
    def test_liquid_last_and_all_book_inner(self):
        from gallery import inspect, summary

        bar = dict(prev=100, upper=110, lower=90, close=100, qty=0, high=100, low=100)
        entries = []
        for row in tape({}):
            if 16 <= row[0] <= 252:
                row = (*row[:4], 100, 101, *row[6:])
                fields = [
                    str(n)
                    for p in (*range(100, 95, -1), *range(101, 106))
                    for n in (p, 100)
                ] + ["100", "5", "5"]
            else:
                fields = [""] * 23
            entries.append((row, fields, (2, 1)))
        d = inspect(bar, entries)
        v = summary([d])
        self.assertEqual(
            (v["inner_coverage_pct"], v["quiet_full_pct"], v["quiet_one_pct"]),
            (100, 100, 100),
        )
        self.assertEqual((v["cancelled_mean"], v["accepted_mean"]), (1, 2))
        self.assertEqual(d["points"][1]["inner"], [5, 5])
        self.assertIsNone(d["points"][0]["inner"])
        self.assertEqual(d["points"][1]["flow"], (2, 1))
        entries[15][1][20] = "101"
        with self.assertRaises(ValueError):
            inspect(bar, entries)

    def test_mismatched_counts_and_crossed_quotes(self):
        with self.assertRaises(ValueError):
            frame(([(100, 1200)], [(100, 700)]), 100, 90, 110)
        with self.assertRaises(ValueError):
            frame(([(99, 1200)], [(101, 700)]), 100, 90, 110, (3, 2))
