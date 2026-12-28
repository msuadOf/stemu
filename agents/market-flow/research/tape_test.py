"""逐笔复核的极小反例。"""
import unittest
from tape import breakdown, analyze


def trade(t, p, side="Sell"):
    return dict(tick=t, price_cents=p, phase="ClosingAuction" if side is None else "Continuous",
                qty=100, side=side, seller=9, sell_order=t, motive="InstitutionIntraday",
                before=dict(bid_depth="0", bid_cents=None, ask_cents=str(p)))


class TapeTests(unittest.TestCase):
    def test_buy_can_trade_lower_after_queue_lost(self):
        rows = [trade(17, 110), trade(20, 102, "Buy"), trade(20, 104), trade(21, 110)]
        r = breakdown(rows, 18, 20, 110, 100)
        self.assertEqual((r["low"], r["high"], r["range_pct"]), (102, 110, 8))
        self.assertEqual((r["jump_cents"], r["gap_ticks"], r["active"]), (8, 3, "Buy"))
        self.assertEqual((r["bid"], r["bid_depth"], r["sell_qty_to_low"]), (None, 0, 0))

    def test_hot_passive_and_later_active_sales_do_not_explain_first_low(self):
        rows = [trade(17, 110), trade(19, 108, "Buy"), trade(20, 104), trade(21, 107)]
        for row in rows:
            row["motive"] = "Hot.Momentum"
        r = breakdown(rows, 18, 19, 110, 100)
        self.assertEqual((r["hot_qty_to_low"], r["hot_active_to_low"]), (200, 100))
        self.assertEqual(r["hot_qty_below"], 300)

    def test_call_auction_may_set_day_low(self):
        rows = [trade(15, 104), trade(16, 98), trade(17, 110), trade(20, 109),
                trade(21, 108), trade(255, 103, None)]
        r = breakdown(rows, 17, 20, 110, 100)
        self.assertEqual((r["continuous_range_pct"], r["range_pct"]), (1, 6))
        self.assertEqual((r["low_tick"], r["active"], r["sell_qty_to_low"]), (255, None, 200))

    def test_queue_loss_without_print_is_not_a_zero_range(self):
        r = breakdown([trade(20, 110)], 19, 21, 110, 100)
        self.assertIsNone(r["range_pct"])

    def test_auction_only_has_no_continuous_range_or_fictitious_previous_trade(self):
        r = breakdown([trade(255, 105, None)], 19, None, 110, 100)
        self.assertIsNone(r["continuous_range_pct"])
        self.assertIsNone(r["jump_cents"])
        self.assertEqual(r["range_pct"], 0)

    def test_no_end(self):
        with self.assertRaisesRegex(ValueError, "end"):
            analyze(iter([dict(type="start", ticks_per_minute=1, seed=3, codes=["000001"], days=1)]))
