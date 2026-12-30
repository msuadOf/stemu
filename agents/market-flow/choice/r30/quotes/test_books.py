"""以真实买卖价和同拍前一时点重算低吸或高抛机会。"""

import unittest
from books import opportunity, classify, streak, paired


class DecisionCase(unittest.TestCase):
    def test_last_and_anchor(self):
        self.assertEqual(opportunity(30228, 30228, 30214, 30215, False), 30215)
        self.assertEqual(opportunity(30228, 30228, 30214, 30215, True), 30228)
        self.assertEqual(opportunity(30228, 30228, 30226, 30227, False), 30228)
        self.assertEqual(opportunity(30228, 30210, 30214, 30215, False), 30228)
        self.assertEqual(opportunity(30228, 30228, 0, 30215, False), 30228)

    def test_threshold_in_bp(self):
        self.assertEqual(classify(30228, 30215, 0), (-4, "flat"))
        self.assertEqual(classify(10000, 9960, 0), (-40, "buy"))
        self.assertEqual(classify(10000, 10040, 0), (40, "sell"))
        self.assertEqual(classify(10000, 10001, -35), (1, "buy"))
        self.assertEqual(classify(10000, 10001, 35), (1, "sell"))
        with self.assertRaises(ValueError):
            classify(0, 10000, 0)

    def test_reset_streak(self):
        self.assertEqual(streak([17, 18, 19, 21]), 3)
        self.assertEqual(streak([]), 0)
        with self.assertRaises(ValueError):
            streak([1, 1])

    def test_book(self):
        self.assertEqual(paired(102, 103), 1)
        self.assertEqual(paired(0, 103), 0)
        with self.assertRaises(ValueError):
            paired(103, 102)
        with self.assertRaises(ValueError):
            paired(103, 103)
