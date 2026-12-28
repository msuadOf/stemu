"""逐笔路径须尊重成交先后顺序，自成交另计。"""
import unittest
from path_stats import PathStats


class TestPath(unittest.TestCase):
    def test_peak_before_low_is_not_a_rebound(self):
        s = PathStats()
        for p in (1000, 980, 990, 991, 970):
            s.trade(p, 100, False, True)
        self.assertEqual((s.bounce, s.gaps, s.pairs), (11, 2, 4))

    def test_auction_and_same_owner(self):
        s = PathStats()
        s.trade(110, 100, False, False)
        s.trade(100, 200, True, True)
        s.trade(95, 200, False, False)
        self.assertEqual((s.gaps, s.pairs, s.self_qty, s.qty), (1, 1, 200, 500))
