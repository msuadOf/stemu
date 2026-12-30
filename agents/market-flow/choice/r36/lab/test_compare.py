"""在合并逐笔和市场统计前拒绝错分母、混组或漏种子。"""

import unittest
from compare import join, require_keys, matched


class Paired(unittest.TestCase):
    def test_keys(self):
        require_keys({("wait", 16, 7): 42}, [("wait", 16, 7)])
        with self.assertRaises(ValueError):
            require_keys({("wait", 16, 7): 42}, [("wait", 316, 7)])

    def test_join(self):
        m = dict(zero=100, minutes=200, zero_pct=50, days=1)
        orders = dict(
            retail_filled=31,
            retail_orders=100,
            retail_zero_filled=2,
            retail_zero_orders=20,
            retail_pct=31,
            retail_zero_pct=10,
        )
        self.assertEqual(join(m, orders)["retail_pct"], 31)
        for key, bad in [
            ("retail_filled", 32),
            ("retail_zero_orders", 101),
            ("retail_zero_filled", 32),
            ("retail_zero_pct", 11),
        ]:
            with self.assertRaises(ValueError):
                join(m, dict(orders, **{key: bad}))

    def test_pairs(self):
        a = {i: dict(zero=i) for i in range(7)}
        b = {i: dict(zero=6 - i) for i in range(7)}
        self.assertEqual(matched(a, b, "zero"), (3, 1, 3, 0))
        del b[2]
        with self.assertRaises(ValueError):
            matched(a, b, "zero")
