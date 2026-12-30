"""被动报价按原折让复算，逐笔成交与终结必须守恒。"""

import unittest
from retry import passive, close


class TestRetry(unittest.TestCase):
    def test_reprice(self):
        self.assertEqual(passive(36903, 33242, 6, 29527), 33235)
        self.assertEqual(passive(100, 100, 0, 99), 99)
        self.assertEqual(passive(100, 100, 1, 99), 0)
        with self.assertRaises(ValueError):
            passive(98, 100, 0, 90)

    def test_finish(self):
        close(100, 40, 60)
        close(100, 100, 0)
        with self.assertRaises(ValueError):
            close(100, 40, 50)
        with self.assertRaises(ValueError):
            close(100, 120, -20)
