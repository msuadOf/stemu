import unittest
from types import SimpleNamespace

from review import Book, decision, stable


class ReviewTest(unittest.TestCase):
    def test_queue_after_partial_fill(self):
        b = Book()
        b.add(1, 2, 0, 1, 301, 500, 19)
        b.add(2, 2, 0, 1, 300, 500, 18)
        b.add(3, 4, 0, 1, 301, 100, 21)
        b.remove(1, 300)
        self.assertEqual(b.snapshot(2, 0, 32), (700, 301, 301, 300, 13, 2))
        b.remove(1, 200)
        self.assertEqual(b.snapshot(2, 0, 32), (500, 300, 301, 100, 14, 1))
        with self.assertRaises(ValueError):
            b.remove(2, 501)

    def test_best_sell_then_time(self):
        b = Book()
        b.add(1, 2, 0, -1, 301, 100, 19)
        b.add(2, 2, 0, -1, 301, 200, 18)
        b.add(3, 4, 0, -1, 300, 100, 21)
        self.assertEqual(b.snapshot(2, 0, 32), (-300, 301, 300, 100, 14, 2))
        b.remove(3, 100)
        self.assertEqual(b.snapshot(2, 0, 32), (-300, 301, 301, 300, 14, 2))

    def test_already_cancelled(self):
        r = SimpleNamespace(delta=400, want=200, ask=310, bid=309, limit=310)
        self.assertEqual(
            decision(r, "trim", (300, 308, 309, 100, 3, 1)), ("excess", True, True)
        )
        r.limit = 309
        self.assertEqual(
            decision(r, "trim", (300, 308, 309, 100, 3, 1)), ("excess", False, True)
        )
        r.want = 0
        self.assertEqual(
            decision(r, "veto", (-300, 310, 310, 500, 3, 1)), ("other", False, False)
        )

    def test_strict_flip_proxy(self):
        obs = dict(held=400, ask=100, bid=99, score="-20", trades=3, cost=88)
        a = SimpleNamespace(**obs)
        self.assertTrue(stable(a, a))
        for key in obs:
            self.assertFalse(stable(a, SimpleNamespace(**{**obs, key: 0})))
