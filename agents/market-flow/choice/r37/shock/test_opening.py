"""开盘集合无成交时，不能用延续的价格补一个平开。"""

from unittest import TestCase
from opening import gap


class TestOpening(TestCase):
    def test_empty_and_flat_are_separate(self):
        self.assertIsNone(gap(1000, "", "0"))
        self.assertEqual(gap(1000, "1000", "100"), 0)
        self.assertEqual(gap(1000, "990", "100"), -100)
        with self.assertRaises(ValueError):
            gap(1000, "", "100")
