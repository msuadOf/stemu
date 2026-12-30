"""配对实验必须保留逐笔顺序、分母和异常账户证据。"""

from unittest import TestCase
from compare import trace, rate, checked


class Compare(TestCase):
    def test_rate(self):
        self.assertEqual(rate(2, 50), 40)
        self.assertIsNone(rate(0, 0))
        with self.assertRaises(ValueError):
            rate(1, 0)

    def test_self(self):
        checked(875, 0)
        with self.assertRaises(ValueError):
            checked(875, 100)
        with self.assertRaises(ValueError):
            checked(874, 0)

    def test_identity(self):
        sample = ["F31,2\n", "X32,8\n", "F31,1\n", "T33,1\n"]
        self.assertEqual(trace(sample), (["X32,8\n"], ["F31,2\n", "F31,1\n"]))
        self.assertNotEqual(trace(sample), trace(reversed(sample)))
