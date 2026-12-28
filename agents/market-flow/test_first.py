"""首笔双腿须能回查同一证券当日的原始委托。"""
import unittest
from first import Opening, report


class OpeningTest(unittest.TestCase):
    def test_link_auction_order_to_continuous_execution(self):
        day = Opening()
        day.update(dict(type="tick", tick=1, last_cents=1050))
        for order, side, reason in [(1, "Buy", "Add"), (2, "Sell", "Reduce")]:
            day.update(dict(type="order", phase="CallAuction", fact={"kind": {"Submitted": {
                "order": order, "side": side, "account": str(order + 3),
                "motive": {"Retail": {"action": reason, "reason": "PositionRisk"}},
            }}}))
        trade = dict(type="trade", phase="Continuous", tick=18, side="Sell",
                     price_cents=1030, buy_order=1, sell_order=2, buyer=4, seller=5)
        with self.assertRaises(ValueError):
            day.update(dict(trade, buyer=5))
        day.update(trade)
        day.update(dict(trade, tick=19, price_cents=1032))
        self.assertEqual(day.first["price"], 1030)
        self.assertEqual(day.first["buy"], "Retail.PositionRisk")
        self.assertEqual(day.first["buy_phase"], "CallAuction")
        self.assertEqual(day.first["phase"], "Continuous")
        self.assertEqual((day.buy, day.sell), (1, 1))
        with self.assertRaises(ValueError):
            day.finish(dict(volume=100, open=1040))

    def test_empty_day_has_no_opening_trade(self):
        day = Opening()
        day.update(dict(type="tick", tick=1, last_cents=1050))
        day.finish(dict(volume=0, open=1050))
        self.assertEqual(day.first, {})
        with self.assertRaises(ValueError):
            day.finish(dict(volume=100, open=1050))

    def test_partial_trace_cannot_be_published(self):
        start = dict(type="start", seed=2, days=1, codes=["000812"])
        tick = dict(type="tick", seed=2, date="2030-01-02", code="000812", tick=1,
                    last_cents=285, day_end=True, bar=dict(volume=0, open=285))
        end = dict(seed=2, type="end")
        rows = list(report([start, tick, end]))
        self.assertEqual(rows[0]["reference"], 285)
        for broken in ([start, tick], [start, end], [start, tick, end, tick]):
            with self.assertRaises(ValueError):
                report(broken)
