"""配对实验必须保留交互、分母和异常账户证据。"""

from unittest import TestCase
from compare import contrast, rate, checked


class Compare(TestCase):
    def test_interaction(self):
        self.assertEqual(
            contrast(20, 25, 24, 22),
            dict(keep=5, guard=4, combo=2, guard_after_keep=-3, interaction=-7),
        )
        self.assertEqual(contrast(1, 1, 1, 1)["interaction"], 0)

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
