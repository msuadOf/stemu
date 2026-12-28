"""封板与逐笔申报核对。"""
import unittest
from queue_audit import Session


class TestSession(unittest.TestCase):
    def test_reseal_and_day_end_are_distinct(self):
        day = Session()
        day.tick(16, True)
        day.tick(17, True)
        day.tick(18, False)
        day.tick(19, True)
        day.tick(20, True)
        self.assertEqual(day.duration, 2)
        self.assertEqual(day.reseals, 1)
        self.assertEqual(day.loss, 18)

    def test_kept_queue_is_censored(self):
        day = Session()
        day.tick(32, True)
        day.tick(33, True)
        self.assertIsNone(day.loss)
        self.assertEqual(day.duration, 2)

    def test_no_seal_has_no_loss(self):
        day = Session()
        day.tick(16, False)
        self.assertIsNone(day.first)
        self.assertIsNone(day.loss)
        self.assertEqual(day.duration, 0)

    def test_following_order_and_loss_are_counted_on_their_own_tick(self):
        import json
        from queue_audit import audit
        rows = [dict(type="start", days=1, codes=["A"], ticks_per_minute=1)]
        for tick in range(16, 253):
            common = dict(tick=tick, phase="Continuous", date="2030-01-02", code="A")
            if tick == 17:
                order = dict(side="Buy", motive={"Hot": {"style": "Momentum"}}, qty="500")
                rows.append(dict(common, type="order", fact={"kind": {"Submitted": order}}))
                rows.append(dict(common, type="trade", side="Sell", price_cents=100, qty=100))
                rows.append(dict(common, type="cancel"))
            rows.append(dict(common, type="tick", bids=[[100, 300]] if tick == 16 else [],
                             asks=[], upper=100))
        rows.append(dict(type="end"))
        lines = [json.dumps(dict(seed=7, **r)) for r in rows]
        day, = audit(lines)
        self.assertEqual((day["momentum_bids"], day["momentum_qty"]), (1, 500))
        self.assertEqual((day["loss_upper_sold"], day["prior_upper_bid"], day["loss_terminations"]),
                         (100, 300, 1))
        with self.assertRaises(ValueError):
            audit(lines[:-1])
