"""确认按交易方向统计价格变化，午间不跨段。"""

import unittest

from impact import measure


class ImpactTests(unittest.TestCase):
    def test_sell_and_buy_use_previous_visible_trade(self):
        last = {t: None for t in range(16, 253)}
        last.update({16: 1000, 18: 997, 20: 998, 24: 999, 135: 1000, 136: 1002})
        self.assertEqual(measure(last, 18, "Sell"), (3, 2))
        # 买入前末笔为 997，五分钟后可见 999，较买入前上涨两分。
        self.assertEqual(measure(last, 20, "Buy"), (1, 2))
        self.assertIsNone(measure(last, 16, "Buy"))
        self.assertIsNone(measure(last, 135, "Buy"))
        self.assertIsNone(measure(last, 136, "Buy"))
        with self.assertRaises(ValueError):
            measure(last, 19, "Buy")
