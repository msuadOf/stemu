"""确认持续性、实成反馈、跨日隔离与多人同拍撤出的口径。"""

from unittest import TestCase
from personal import evaluate, flips, concurrent


class Tests(TestCase):
    def test_reset(self):
        evidence = [
            (6, 10000, 101, 30000),
            (7, 10000, 101, 1),
            (8, 10000, 101, 30000),
            (9, 10000, 101, 30000),
        ]
        self.assertEqual(
            evaluate(5, 10000, 100, 10000, 0.8, evidence), (18, 4, 2, 3, False, "stay")
        )
        evidence.append((10, 10000, 101, 30000))
        self.assertEqual(
            evaluate(5, 10000, 100, 10000, 0.8, evidence), (18, 5, 3, 3, True, "outbid")
        )

    def test_cost(self):
        self.assertEqual(
            evaluate(1, 10000, 100, 10000, 0.8, [(20, 10000, 0, 0)])[-1], "cost"
        )
        self.assertEqual(
            evaluate(1, 10000, 100, 10000, 0.8, [(20, 9000, 0, 0)])[-1], "stay"
        )
        with self.assertRaises(ValueError):
            evaluate(1, 10000, 100, 10000, 0.8, [(20, 9001, 0, 0), (21, 9002, 0, 0)])

    def test_flips(self):
        data = [
            (20, 526, 2, "Buy"),
            (23, 526, 2, "Sell"),
            (25, 526, 2, "Buy"),
            (255, 526, 3, "Buy"),
            (256, 526, 3, "Sell"),
        ]
        self.assertEqual(flips(data), [(23, 526, 2, 3), (25, 526, 2, 2)])

    def test_cohort(self):
        rows = [
            dict(owner=o, code="600101", end=t, reason="Voluntary", price=100)
            for o, t in [(526, 3), (528, 3), (530, 4)]
        ]
        self.assertEqual(concurrent(rows), (1, 0))
        rows[2]["end"] = 3
        self.assertEqual(concurrent(rows), (1, 1))
        rows[1]["reason"] = "DayEnd"
        self.assertEqual(concurrent(rows), (1, 0))

    def test_empty_after_mass_cancel(self):
        from personal import disappeared

        rows = [
            dict(
                owner=o,
                code="600101",
                end=3,
                reason="Voluntary",
                price=100,
                remaining=q,
            )
            for o, q in [(526, 50), (528, 70)]
        ]
        before = {(3, "600101"): (100, 120)}
        self.assertEqual(disappeared(rows, before, {(3, "600101"): None}), (1, 1))
        self.assertEqual(disappeared(rows, before, {(3, "600101"): 98}), (1, 0))
        self.assertEqual(
            disappeared(rows, {(3, "600101"): (100, 121)}, {(3, "600101"): None}),
            (0, 0),
        )
        self.assertEqual(
            disappeared(rows, {(3, "600101"): (101, 120)}, {(3, "600101"): None}),
            (0, 0),
        )
