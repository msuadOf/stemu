"""测量成交增加是否伴随买盘消失或连续收于跌停。"""

import unittest
from tail import streak, draw, reversal


class Tails(unittest.TestCase):
    def test_streak(self):
        self.assertEqual(streak([False, True, True, False, True]), 2)
        self.assertEqual(streak([False]), 0)

    def test_price(self):
        self.assertEqual(draw([200, 240, 180, 200]), 2500)
        self.assertEqual(draw([100, 110, 120]), 0)
        with self.assertRaises(ValueError):
            draw([100, 0])

    def test_balance(self):
        self.assertEqual(reversal([0, 1, 1, 0], [1, 0, 1, 0]), (1, 1))
        with self.assertRaises(ValueError):
            reversal([1], [])
