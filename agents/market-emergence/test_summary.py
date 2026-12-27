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
