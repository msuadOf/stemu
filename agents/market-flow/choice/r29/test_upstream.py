"""检验单拍归因不能混用不同账户，报价和成交分开。"""

import unittest
from upstream import window, eligible, split


class Check(unittest.TestCase):
    def test_window(self):
        self.assertEqual(window(0, 0, 0), "upstream")
        self.assertEqual(window(3, 0, 0), "learn")
        self.assertEqual(window(3, 2, 0), "budget")
        with self.assertRaises(ValueError):
            window(3, 2, 1)
        with self.assertRaises(ValueError):
            window(0, 1, 0)

    def test_threshold(self):
        self.assertTrue(eligible(0, 0, 0, 10000, 10000, 0, 9960))
        self.assertFalse(eligible(0, 0, 0, 10000, 9990, 0, 9960))
        self.assertFalse(eligible(16, 0, 0, 10000, 10000, 0, 9960))
        self.assertFalse(eligible(0, 40, 0, 10000, 10000, 0, 9960))
        self.assertFalse(eligible(0, 0, 0, 10000, 10000, 9800, 9960))

    def test_mutually_exclusive(self):
        self.assertEqual(split([]), "not_due")
        self.assertEqual(split(["skip"]), "attention")
        self.assertEqual(split(["skip", "risk"]), "risk")
        self.assertEqual(split(["floor_signal", "risk"]), "mixed")

    def test_combination(self):
        from upstream import combination

        self.assertEqual(combination([]), "not_due")
        self.assertEqual(combination(["skip", "skip"]), "attention")
        self.assertEqual(combination(["risk", "skip", "risk"]), "risk")
        self.assertEqual(combination(["shares", "risk", "skip", "risk"]), "risk+shares")
