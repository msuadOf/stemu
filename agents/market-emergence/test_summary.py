"""核验分母和条件样本，不把缺少回撤样本报告成回撤为零。"""
import unittest
from summary import summarize


class SummaryTests(unittest.TestCase):
    def test_conditions(self):
        upper = dict(prev=100, upper=110, lower=90, high=110, low=100, close=110,
                     qty=800, upper_qty=500, lower_qty=0, sealed_ticks=3, lower_sealed=0,
                     reopened=1, after_low=99, float=10_000)
        lower = dict(upper, high=100, low=90, close=90, upper_qty=0, lower_qty=400,
                     sealed_ticks=0, lower_sealed=1, reopened=0, after_low=None)
        self.assertEqual(summarize([upper,lower]), [2, 0, 10, 8, 1, 1, 1, 1, 1, 1, 3, 500, 400, 1, 1, 10])
        self.assertIsNone(summarize([lower])[-1])

    def test_horizon(self):
        from summary import after_warmup
        rows = {("horizon", s, f"2030-01-{day:02}", code): {"prev":100,"close":100}
                for s in [42,7,13] for day in range(1,26) for code in ["600101","002156","300260","600610","000812"]}
        kept = after_warmup(rows)
        self.assertEqual(len(kept), 300)
        self.assertEqual(min(k[2] for k in kept), "2030-01-06")
        rows[("horizon",7,"2030-01-06","000812")]["prev"] = 99
        with self.assertRaises(ValueError):
            after_warmup(rows)
        del rows[("horizon",7,"2030-01-06","000812")]
        with self.assertRaises(ValueError):
            after_warmup(rows)

    def test_after_break_metrics(self):
        from summary import seal_profile
        r = dict(prev=100, upper=110, lower=90, high=110, low=100, close=110, qty=1000,
                 upper_qty=800, sealed_ticks=12, reopened=1, after_low=100, post_break_high=108,
                 post_seal_upper_qty=500, upper_retail=100, upper_inst=400, upper_hot=0,
                 below_retail=200, below_inst=0, below_hot=0)
        self.assertEqual(seal_profile([r]), [8, 500, 400, 200, 0])
        for bad in [dict(upper_hot=1), dict(below_retail=300), dict(after_low=None),
                    dict(post_break_high=99), dict(sealed_ticks=0), dict(reopened=0)]:
            with self.assertRaises(ValueError):
                seal_profile([{**r, **bad}])

    def test_separate_seeds(self):
        from summary import after_warmup
        rows = {("holdout", s, f"2030-01-{day:02}", code): {"prev":100,"close":100}
                for s in [31, 59, 89] for day in range(1,26) for code in ["600101","002156","300260","600610","000812"]}
        self.assertEqual(len(after_warmup(rows, "holdout")), 300)
        with self.assertRaises(ValueError):
            after_warmup(rows)
