"""实验统计按成交、封单和跨日方向分开计数。"""
import unittest
from compare import metrics, validate


class CompareTest(unittest.TestCase):
    def test_zero_breaks_streak_and_is_not_a_limit_trade(self):
        def day(n, close, qty):
            return dict(seed=42, code="600101", date=f"2030-01-0{n}", prev=100, high=100,
                        low=close, close=close, qty=qty, float=10000, upper=110, lower=90,
                        upper_qty=0, lower_qty=0, sealed_ticks=0, reopened=0,
                        after_low=None, post_break_high=None, post_seal_upper_qty=0)
        rows = [day(1, 99, 100), day(2, 100, 0), day(3, 99, 100)]
        result = metrics(rows)
        self.assertEqual((result["zero"], result["down_days"], result["longest_decline"]), (1, 2, 1))
        self.assertIsNone(result["post_amp"])
        self.assertIsNone(result["reopen_pct"])

    def test_incomplete_or_duplicate_sample_fails(self):
        row = dict(seed=42, code="600101", date="2030-01-02")
        for rows in ([row], [row, row]):
            with self.assertRaises(ValueError):
                validate(rows, "train")
