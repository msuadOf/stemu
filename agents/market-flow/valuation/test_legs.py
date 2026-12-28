"""逐笔卖买双方的申报原因可以不同，不能由 Trade.side 推断身份。"""
import unittest
from legs import summarize


def sample():
    base = dict(seed=42, date="2030-01-02", code="600101")
    yield dict(type="start", seed=42, codes=["600101"], days=1, version=1)
    for account, side, motive in [(1, "Sell", {"InstitutionPlan": {"opinion": {"signal_score_bp": -10}}}),
                                  (2, "Buy", "InstitutionIntraday")]:
        order = dict(order=account, account=str(account), side=side, qty="150", motive=motive)
        yield dict(base, type="order", fact=dict(kind=dict(Submitted=order)))
    for qty, side in [(100, "Sell"), (50, None)]:
        yield dict(base, type="trade", buyer=2, seller=1, buy_order=2, sell_order=1, qty=qty, side=side)
    yield dict(base, type="tick", day_end=True, bar=dict(volume=150))
    yield dict(type="end", seed=42)


class AttributionTest(unittest.TestCase):
    def test_partial_order_and_auction(self):
        rows = {r["side"]: r for r in summarize(sample())}
        self.assertEqual(rows["Sell"]["motive"], "InstitutionPlan.negative")
        self.assertEqual(rows["Sell"]["active_qty"], 100)
        self.assertEqual(rows["Buy"]["active_qty"], 0)
        for row in rows.values():
            self.assertEqual((row["qty"], row["trades"], row["first_trades"]), (150, 2, 1))

    def test_wrong_owner_truncation_and_overfill_fail(self):
        for index, change in [(3, {"buyer": 1}), (4, {"qty": 51}), (5, {"bar": dict(volume=100)})]:
            rows = list(sample())
            rows[index].update(change)
            with self.assertRaises(ValueError):
                list(summarize(rows))
        with self.assertRaises(ValueError):
            list(summarize(list(sample())[:-1]))
