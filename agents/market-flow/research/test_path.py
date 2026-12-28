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

    def test_each_traded_day_must_close_once(self):
        from path_stats import analyze
        import json

        start = dict(type="start", seed=1, ticks_per_minute=1, days=1, codes=["600101"])
        trade = dict(type="trade", seed=1, date="D", code="600101", buyer=1, seller=2,
                     price_cents=100, qty=100, phase="Continuous")
        close = dict(type="tick", seed=1, date="D", code="600101", day_end=True,
                     bar=dict(volume=100))
        end = dict(type="end", seed=1)
        daily = [dict(seed=1, date="D", code="600101", qty=100, close=100, low=100, prev=101)]
        for ticks in ([], [close, close]):
            with self.assertRaises(ValueError):
                list(analyze(map(json.dumps, [start, trade, *ticks, end]), daily))
