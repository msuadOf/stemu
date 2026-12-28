"""核对真实委托关联、连续下跌窗口和反向成交配对。"""
import unittest
from memory import analyze, origin


def trace(days):
    yield dict(type="start", version=1, codes=["A"], days=len(days), ticks_per_minute=1, seed=7)
    for d, events in enumerate(days):
        prev = 100-d
        qty = 0
        for tick in range(1, 256):
            base = dict(code="A", date=f"2030-01-{2+d:02}", tick=tick, seed=7,
                        phase="Continuous" if 16 <= tick <= 252 else "CallAuction")
            for j, (when, buyer, seller, price, shares) in enumerate(events):
                if when != tick:
                    continue
                for side, owner, number in (("Buy", buyer, 2*j), ("Sell", seller, 2*j+1)):
                    motive = "InstitutionIntraday" if owner < 10 else {"Retail": {"reason": "PersonalAnalysis"}}
                    if owner == 1 and side == "Buy":
                        motive = {"InstitutionPlan": {"opinion": {"signal_score_bp": 10, "source": "Blended"}}}
                    order = dict(account=str(owner), order=number, side=side, qty=str(shares), motive=motive)
                    yield dict(base, type="order", fact={"kind": {"Submitted": order}})
                qty += shares
                yield dict(base, type="trade", buyer=buyer, seller=seller, price_cents=price,
                           qty=shares, buy_order=2*j, sell_order=2*j+1, side="Buy" if tick >= 16 else None)
            yield dict(base, type="tick", day_end=tick == 255, last_cents=prev,
                       bar={"volume": qty, "close": events[-1][3] if events else prev} if tick == 255 else None)
    yield dict(type="end", seed=7)


class TestMemory(unittest.TestCase):
    def test_window_precedes_entry_and_followup_can_leave_window(self):
        decline = [[(16, 3, 11, 99-d, 100)] for d in range(5)]
        flows, exits = analyze(trace(decline + [[(16, 1, 11, 96, 100)], [(18, 11, 1, 97, 200)]]))
        buy = next(r for r in flows if r["origin"] == "InstitutionPlan.Blended.positive")
        self.assertEqual((buy["after_five"], buy["buy"], buy["active_buy"], buy["dip"]), (1, 100, 100, 0))
        self.assertEqual((exits[0]["after_five"], exits[0]["sell_origin"], exits[0]["later_higher"]),
                         (1, "InstitutionIntraday", 100))
        self.assertFalse(any(r["after_five"] and r["sell"] and r["origin"] == "InstitutionIntraday"
                             for r in flows))

    def test_partial_loss_consumed_same_tick_and_self_excluded(self):
        flows, exits = analyze(trace([[(10, 1, 1, 90, 200), (16, 1, 11, 90, 300),
                                       (16, 11, 1, 95, 300), (17, 11, 1, 89, 100)],
                                      [(16, 11, 1, 94, 300)]]))
        row = next(r for r in exits if r["buy_origin"].startswith("InstitutionPlan"))
        self.assertEqual((row["same"], row["same_higher"], row["later_higher"]), (100, 0, 200))
        buy = next(r for r in flows if r["origin"].startswith("InstitutionPlan"))
        self.assertEqual((buy["dip"], buy["buy"], buy["censored"]), (300, 300, 0))

    def test_expiry_censoring_and_auction(self):
        flows, exits = analyze(trace([[(10, 1, 11, 90, 100)], [], [], [], [(16, 11, 1, 94, 300)]]))
        self.assertEqual(exits, [])
        buy = next(r for r in flows if r["origin"].startswith("InstitutionPlan"))
        self.assertEqual((buy["active_buy"], buy["unpaired"], buy["censored"]), (0, 100, 0))
        self.assertEqual(next(r["censored"] for r in flows if r["origin"] == "Retail.PersonalAnalysis"), 300)

    def test_incomplete_or_unknown(self):
        with self.assertRaises(ValueError):
            analyze(list(trace([[]]))[:-1])
        with self.assertRaises(ValueError):
            origin({"Unknown": {}})
