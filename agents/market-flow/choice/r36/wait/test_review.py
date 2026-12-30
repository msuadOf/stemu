"""用实际订单价和受理拍核对复核资格及跨拍的订单生命周期。"""

import unittest
from review import queue, feedback, subsequent, Item


class TestReview(unittest.TestCase):
    def test_best_and_age(self):
        old = [
            Item(16, True, 500, 200),
            Item(18, True, 510, 400),
            Item(19, True, 510, 300),
        ]
        self.assertEqual(queue(old, 26, 514, 515), (True, 8, 4))
        self.assertEqual(
            queue([Item(13, False, 530, 800)], 23, 514, 515), (False, 10, 15)
        )
        with self.assertRaises(ValueError):
            queue([*old, Item(20, False, 520, 600)], 26, 514, 515)
        with self.assertRaises(ValueError):
            queue(old, 15, 514, 515)

    def test_feedback(self):
        self.assertAlmostEqual(feedback(17, 0.5, 2, 3, None), 0.375)
        self.assertLess(feedback(17, 0.5, 2, 3, 4), 0.375)

    def test_roles(self):
        from review import aggressor

        self.assertTrue(aggressor("maker", "Sell"))
        self.assertFalse(aggressor("maker", "Buy"))
        self.assertTrue(aggressor("taker", "Buy"))
        self.assertFalse(aggressor("taker", None))
        with self.assertRaises(ValueError):
            aggressor("taker", "unknown")

    def test_receipt(self):
        order = Item(19, True, 510, 300)
        self.assertEqual(subsequent(order, 21, 100), 200)
        self.assertEqual(subsequent(order, 22, 200), 0)
        with self.assertRaises(ValueError):
            subsequent(order, 22, 1)
        with self.assertRaises(ValueError):
            subsequent(Item(19, True, 510, 300), 18, 100)


class DipBuyer(unittest.TestCase):
    def test_causal_review(self):
        from review import next_dip

        self.assertEqual(next_dip(22, 37, "PositionRisk", -100), "reduce")
        self.assertEqual(next_dip(22, 37, "PositionRisk", 100), "add")
        self.assertEqual(next_dip(22, 37, "NoSignal", 0), "other")
        self.assertIsNone(next_dip(22, 38, "PositionRisk", -100))
        self.assertIsNone(next_dip(252, 271, "PositionRisk", -100))
        with self.assertRaises(ValueError):
            next_dip(22, 22, "PositionRisk", 100)
