"""验证技术面的涨跌累计、舍入、空日与活动 K 来源。"""

import unittest
from window import technical, window


class Window(unittest.TestCase):
    def test_flat(self):
        flat = technical([100] * 60)
        self.assertEqual(
            (flat["sma20"], flat["sma60"], flat["rsi"], flat["technical"]),
            (100, 100, 50, 0),
        )
        with self.assertRaises(ValueError):
            technical([100] * 59)

    def test_active(self):
        prior = [100] * 60
        self.assertEqual(window(prior, None), prior)
        self.assertEqual(window(prior, 110), [100] * 59 + [110])
        self.assertEqual(prior, [100] * 60)
        self.assertEqual(technical(window(prior, 110))["rsi"], 100)
        with self.assertRaises(ValueError):
            window(prior, 0)

    def test_unit(self):
        row = technical([20000] * 40 + [19000] * 20)
        self.assertEqual(row["sma60"], 19667)
        self.assertEqual(row["sma_bp"], -339)
        self.assertEqual(row["sma_score"], -6780)
        self.assertEqual(row["technical"], -4746)
