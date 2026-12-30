"""保护后排队和主动实成不能混计。"""

import unittest
from compare_retail import classify, first_difference


class TestCompareRetail(unittest.TestCase):
    def test_crossing(self):
        self.assertEqual(classify(100, 99, 101, 101, 100), "guard")
        self.assertEqual(classify(-100, 99, 101, 99, 99), "cross")
        self.assertEqual(classify(-100, 99, 101, 100, 100), "rest")
        self.assertEqual(classify(200, 99, 0, 101, 101), "rest")
        with self.assertRaises(ValueError):
            classify(-100, 99, 101, 100, 99)

    def test_prefix(self):
        self.assertEqual(first_difference(["a", "b"], ["a", "z"]), 1)
        self.assertEqual(first_difference(["a"], ["a", "x"]), 1)
        self.assertEqual(first_difference(["a"], ["a"]), None)
