"""秒档分析以连续竞价逐笔成交和拍末盘口为准。"""
import io
import json
import unittest

from seconds import SecondDay, summarize, read_stream


KEY = dict(seed=42, date="2030-01-02", code="600101")


def observe(trades):
    day = SecondDay(KEY, 60, None)
    for n, prices in enumerate(trades, 1):
        phase = "CallAuction" if n == 1 else "Continuous"
        for i, price in enumerate(prices):
            day.consume(dict(type="trade", side=None if n == 1 else "Buy", qty=100, tick=n,
                             phase=phase, buy_order=i, price_cents=price,
                             before=dict(bid_cents="99", ask_cents="101")))
        day.consume(dict(type="tick", phase=phase, tick=n, upper=110, lower=90,
                         bids=[[99, 50 if n == 3 else 100]], asks=[[101, 200]],
                         day_end=False, bar=None))
    return day.report()


class SecondTest(unittest.TestCase):
    def test_auction_excluded_same_second_and_gap(self):
        day = observe([[93], [100, 101], [], [], [104]])
        result = summarize([day])
        self.assertEqual(result["trades"], 3)
        self.assertEqual(result["pairs"], 2)
        self.assertEqual(result["same_second"], 1)
        self.assertEqual(result["gap_p95_s"], 3)
        self.assertEqual(result["jump_max_cents"], 3)
        self.assertEqual(result["jump_over_one_cent"], 1)
        self.assertEqual(result["impact_samples"], 3)
        self.assertEqual(result["recovery_mean_s"], 1)
        self.assertEqual(result["no_trade_seconds"], 2)

    def test_empty_day_and_unrecovered_depth(self):
        result = summarize([observe([[], [], []])])
        self.assertIsNone(result["gap_p95_s"])
        self.assertIsNone(result["impact_mean_bp"])
        self.assertIsNone(result["recovery_mean_s"])
        self.assertEqual(result["recovery_censored"], 1)
        self.assertEqual(result["max_silence_s"], 2)

    def test_groups_weight_by_events_not_by_days(self):
        a = observe([[], [100, 100, 100, 100]])
        b = observe([[], [100], [], [103]]) | dict(seed=7)
        result = summarize([a, b])
        self.assertEqual(result["pairs"], 4)
        self.assertEqual(result["gap_mean_s"], 0.5)
        self.assertEqual(result["jump_mean_cents"], 0.75)
        self.assertEqual(result["gap_p50_s"], 0)
        with self.assertRaises(ValueError):
            summarize([a, a])

    def test_incomplete_and_non_second_streams(self):
        header = dict(type="start", seed=42, days=1, codes=["600101"], version=1, ticks_per_minute=60)
        with self.assertRaisesRegex(ValueError, "缺少 end"):
            read_stream(io.StringIO(json.dumps(header)))
        with self.assertRaisesRegex(ValueError, "秒档"):
            SecondDay(KEY, 1, None)
