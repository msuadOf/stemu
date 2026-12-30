"""区分双边齐备、单边缺档、零成交日和新申报。"""

import unittest
from idle import spread, order


class IdleTest(unittest.TestCase):
    def test_gap_counts(self):
        self.assertEqual(spread("150", "151"), (1, 1, 1))
        self.assertEqual(spread("150", "158"), (1, 0, 8))
        self.assertEqual(spread("", "151"), (0, 0, 0))
        self.assertEqual(spread("150", ""), (0, 0, 0))

    def test_crossed(self):
        with self.assertRaises(ValueError):
            spread("150", "150")
        with self.assertRaises(ValueError):
            spread("158", "154")

    def test_no_trade(self):
        self.assertEqual(order("O,2,14,3,N,P,B,200,515"), (2, 14, 3, "B", "P", 200))
        with self.assertRaises(ValueError):
            order("O,2,14,3,A,P,B,200,515")
