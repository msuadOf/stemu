"""验证零量日恢复可区分单边、双边和仅集合。"""

import unittest
from repair import classify, zero_run


def point(q=0, b=0, s=0, two=0, own=0):
    return dict(
        qty=q, active_buy=b, active_sell=s, two=two, own=own, no_trade=int(q == 0)
    )


class Restore(unittest.TestCase):
    def test_all_status(self):
        for row, expect in [
            (point(), "zero"),
            (point(500), "call"),
            (point(500, 200), "buy"),
            (point(500, 0, 100), "sell"),
            (point(500, 200, 100), "both"),
            (point(500, 200, 100, 1), "two"),
        ]:
            with self.subTest(row=row):
                self.assertEqual(classify(row), expect)

    def test_false_positive(self):
        for row in [
            point(0, 200),
            point(500, 200, 0, 1),
            point(500, 200, 400),
            point(500, own=100),
        ]:
            with self.subTest(row=row), self.assertRaises(ValueError):
                classify(row)

    def test_runs_by_days(self):
        a = ("7", "600101")
        b = ("7", "600610")
        c = ("13", "600610")
        days = {
            (*a, "01"): point(),
            (*a, "02"): point(10),
            (*a, "03"): point(),
            (*b, "02"): point(),
            (*b, "01"): point(),
            (*c, "01"): point(),
        }
        self.assertEqual(zero_run(days), (2, "7", "600610", "02"))
        self.assertEqual(zero_run({(*a, "01"): point(1)}), (0, None, None, None))


class Cases(unittest.TestCase):
    def test_same_day(self):
        from repair import cases

        idle, active = ("7", "600101", "01"), ("7", "600101", "02")
        before = {idle: point(), active: point(100)}
        trial = {active: point(), idle: point(900, 300, 600, 2)}
        rows = cases("200", before, trial, "demo")
        self.assertEqual(
            [(r["date"], r["version"], r["result"]) for r in rows],
            [("01", "main", "zero"), ("01", "demo", "two")],
        )
        self.assertEqual(rows[-1]["active_buy"], 300)
        self.assertEqual(rows[-1]["two"], 2)
        self.assertEqual(rows[-1]["price"], "200")
        self.assertEqual(rows[-1]["seed"], "7")

    def test_day_missing(self):
        from repair import cases

        with self.assertRaises(ValueError):
            cases("200", {("7", "600101", "01"): point()}, {}, "demo")
