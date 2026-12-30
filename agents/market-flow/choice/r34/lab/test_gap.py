"""被动试价需在取 min 后比较，卖一等价也不能排队。"""

import unittest
from demand import verify_price, classify


class QuoteTests(unittest.TestCase):
    def test_buy_passive(self):
        self.assertEqual(verify_price(100, 2, 100, 98, 98, 99), "valid")
        self.assertEqual(verify_price(100, 1, 100, 99, 98, 99), "cross")
        self.assertEqual(verify_price(100, 1, 95, 95, 98, 99), "floor")
        self.assertEqual(verify_price(100, 2, 100, 98, 98, 0), "valid")

    def test_integrity(self):
        with self.assertRaises(ValueError):
            verify_price(100, 2, 100, 99, 98, 99)
        with self.assertRaises(ValueError):
            verify_price(100, -1, 100, 100, 98, 99)

    def test_seller(self):
        self.assertEqual(classify(101, 100, 102, True, False, False, 1), "protected")
        self.assertEqual(classify(101, 100, 100, True, False, False, 1), "cross")
        self.assertEqual(classify(101, 101, 100, True, True, False, 0), "standing")
        self.assertEqual(classify(101, 101, 100, True, True, True, 0), "cancel")
        self.assertEqual(classify(101, 101, 101, True, False, False, 1), "cross")
        self.assertEqual(classify(0, 101, 100, True, False, False, 1), "empty")

    def test_snapshot(self):
        from demand import alternative

        self.assertEqual(alternative(30583, 0.0, 30580), 30580)
        self.assertEqual(alternative(30583, 0.0, 30578), 30580)
        self.assertEqual(alternative(30583, 0.5, 30578), 30578)
        self.assertEqual(alternative(105, 0.5, 100), 104)
