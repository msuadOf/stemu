"""核对真实成交、同股配对和三组分时样本。"""

import unittest
from gallery import pair, annotate, active_row, sample, NAMES, CODES, summary


def candle(mode="dual", code="600610"):
    return dict(
        mode=mode,
        code=code,
        seed=7,
        day=1,
        date="2030-01-02",
        prev=755,
        high=757,
        low=754,
        close=756,
        qty=2100,
        upper=831,
        lower=680,
        own=0,
        active=2,
        silent=118,
        flat=90,
        amplitude_bp=40,
        liquid_zig=0,
        ladder5=235,
        inst_peak=0,
        inst_tick=None,
        inst_net=0,
        inst_run=0,
        inst_sell_peak=0,
        inst_sell_tick=None,
    )


class TestPaired(unittest.TestCase):
    def test_missing_repeated_and_wrong_start(self):
        items = [candle(m) for m in NAMES]
        self.assertEqual(len(pair(items)), 1)
        for bad in (
            items[:-1],
            items + items[:1],
            items[:-1] + [dict(items[-1], prev=756)],
            items[:-1] + [dict(items[-1], date="2030-01-03")],
        ):
            with self.assertRaises(ValueError):
                pair(bad)

    def test_later_previous_close_can_differ(self):
        items = [dict(candle(m), day=2, prev=755 + i) for i, m in enumerate(NAMES)]
        self.assertEqual(len(pair(items)), 1)

    def test_dual_self_trade_is_rejected(self):
        with self.assertRaises(ValueError):
            pair([dict(candle(m), own=int(m == "dual")) for m in NAMES])

    def test_real_side_executions_only(self):
        self.assertEqual(active_row(16, [150, 20, 50, 0], 200, 20), (150, 20, 50, 0))
        for bad in ([100, 10, 100, 0], [-100, 20, 300, 0], [200, 20], [0, 0, 10, 10]):
            with self.assertRaises(ValueError):
                active_row(16, bad, 200, 20)
        with self.assertRaises(ValueError):
            active_row(255, [0, 0, 100, 0], 100, 0)

    def test_order_flow_halts_for_lunch_and_missing_trade(self):
        r = candle()
        r["points"] = [
            dict(tick=t, qty=q, own=0, last=755 if q else None)
            for t, q in [
                (10, 0),
                (134, 100),
                (135, 100),
                (136, 2000),
                (137, 0),
                (138, 100),
                (255, 0),
            ]
        ]
        r["qty"] = 2300
        r["close"] = 755
        active = {
            t: (q, 0, 0, 0)
            for t, q in [
                (10, 0),
                (134, 100),
                (135, 100),
                (136, 2000),
                (137, 0),
                (138, 100),
                (255, 0),
            ]
        }
        modes = {t: (q, 0) for t, (q, *_) in active.items()}
        annotate(r, 755, modes, active)
        self.assertEqual(
            (r["inst_run"], r["inst_peak"], r["inst_tick"]), (2, 2000, 136)
        )
        self.assertEqual(r["inst_buy"], 2300)
        self.assertEqual(r["inst_big"], 1)
        self.assertEqual(r["up"], 0)
        self.assertEqual(r["at_upper"], 0)

    def test_open_must_be_daily_price_or_exact_auction(self):
        r = candle()
        r["points"] = [dict(tick=10, qty=200, own=0, last=755)]
        for opening in (756, 760):
            with self.assertRaises(ValueError):
                annotate(r, opening, {10: (0, 0)}, {10: (0, 0, 0, 0)})

    def test_samples_include_a_real_buy_and_sell_when_observed(self):
        rows = [candle(m, c) for c in CODES for m in NAMES]
        rows[1].update(inst_peak=3500, inst_tick=20)
        rows[4].update(inst_sell_peak=4100, inst_sell_tick=19)
        labels = " ".join(item["label"] for item in sample(rows))
        self.assertIn("机构主动买峰值", labels)
        self.assertIn("机构主动卖峰值", labels)
        self.assertEqual(sample(rows)[0]["code"], "600610")

    def test_summary_never_conflates_unmeasured_and_zero(self):
        with self.assertRaises(ValueError):
            summary([candle("simple"), candle("dual")])
