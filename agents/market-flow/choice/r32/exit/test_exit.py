"""从新计划分量、真实受理与未成余量复核无估值卖压。"""

from unittest import TestCase
from exit_audit import admission, classify, runs, records


class Tests(TestCase):
    def test_sale(self):
        p = ("Growth", -2000, 2000, 500, "Sell", "missing")
        d = ([None, None, None, -2000, None], [4000, 2000, 1000, 2000, 1000])
        self.assertTrue(admission(p, d, "Growth", -2000, 2000, 500, 100, 500))
        for i, v in enumerate(["Balanced", -1999, 500, 400, 0, 501]):
            row = ["Growth", -2000, 2000, 500, 100, 500]
            row[i] = v
            with self.assertRaises(ValueError):
                admission(p, d, *row)
        with self.assertRaises(ValueError):
            admission(
                p,
                ([0, None, None, -2000, None], d[1]),
                "Growth",
                -2000,
                2000,
                500,
                100,
                500,
            )

    def test_direction(self):
        self.assertEqual(
            [classify(x, 2000) for x in [-2000, -1, None, 0, 1999, 2000]],
            ["sell", "weak", "unknown", "weak", "weak", "buy"],
        )

    def test_streak(self):
        self.assertEqual(runs([True, True, False, True, True, True, False]), 3)
        self.assertEqual(runs([False]), 0)

    def test_empty(self):
        with self.assertRaises(ValueError):
            records([], 7, 2)


class InventoryTests(TestCase):
    def test_pending_and_today(self):
        from exit_audit import settle, Book
        from cycles import Step

        b = Book(500, 0, 0)
        settle(
            b,
            {1: Step(100, 0, (1, "T")), 2: Step(0, 100)},
            {1: 300, 3: -200},
            {2: (600, 200), 3: (500, 200), 256: (500, 500)},
        )
        self.assertEqual(b.held, 500)
        with self.assertRaises(ValueError):
            settle(
                Book(500, 0, 0),
                {1: Step(100, 0, (1, "T"))},
                {1: 300, 3: -300},
                {2: (600, 300)},
            )


class CrashTests(TestCase):
    def test_first_cross(self):
        from exit_audit import cross

        trades = [
            (10, "A", "R", "P", 3, 503, 901, 4),
            (18, "S", "R", "P", 1, 501, 900, 7),
            (22, "S", "H", "H", 530, 526, 850, 8),
        ]
        self.assertEqual(cross(1000, trades), trades[1])
        with self.assertRaises(ValueError):
            cross(1000, trades[:1])
