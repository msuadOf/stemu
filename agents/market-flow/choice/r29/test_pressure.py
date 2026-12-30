"""逐拍交叉核对个人成本、账户压力和挂卖占用。"""

import unittest
from pressure import classify, pressure


class Check(unittest.TestCase):
    def test_no_double_count(self):
        self.assertEqual(pressure(4, 1, 1), "both")
        self.assertEqual(pressure(12, 0, 1), "account")
        self.assertEqual(pressure(4, 1, 0), "cost")
        self.assertEqual(pressure(8, 0, 0), "clear")
        with self.assertRaises(ValueError):
            pressure(8, 1, 0)

    def test_shares(self):
        self.assertEqual(classify(0, 0, 0), "flat")
        self.assertEqual(classify(0, 500, 500), "pending")
        self.assertEqual(classify(1, 1, 0), "residue")
        self.assertEqual(classify(65, 165, 100), "pending")
        with self.assertRaises(ValueError):
            classify(20, 300, 200)
