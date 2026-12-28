"""核对观察配对、同主交易、首尾边界和意愿去重。"""
import unittest

from rounds import analyze


def trace(days):
    yield dict(type="start", version=1, codes=["A"], days=len(days),
               ticks_per_minute=1, seed=7)
    for d, events in enumerate(days):
        qty = 0
        for tick in range(1, 256):
            base = dict(code="A", date=f"2030-01-{2+d:02}", tick=tick,
                        phase="Continuous" if 16 <= tick <= 252 else "CallAuction", seed=7)
            for j, (when, buyer, seller, price, shares) in enumerate(events):
                if when != tick:
                    continue
                for side, who, number in (("Buy", buyer, j*2), ("Sell", seller, j*2+1)):
                    order = dict(account=str(who), order=number, side=side, qty=str(shares),
                                 motive="InstitutionIntraday" if who < 10 else {"Retail": {}})
                    yield dict(base, type="order", fact={"kind": {"Submitted": order}})
                qty += shares
                yield dict(base, type="trade", buyer=buyer, seller=seller, price_cents=price,
                           qty=shares, buy_order=j*2, sell_order=j*2+1)
            yield dict(base, type="tick", day_end=tick == 255, last_cents=100,
                       bar={"volume": qty} if tick == 255 else None)
    yield dict(type="end", seed=7)


def inst(days):
    return next(r for r in analyze(trace(days)) if r["kind"] == "Institution")


class TestRounds(unittest.TestCase):
    def test_consume_loss_and_partial_before_profitable_exit(self):
        r = inst([[(16, 1, 11, 95, 300), (17, 11, 1, 90, 100), (18, 11, 1, 98, 100)],
                  [(16, 11, 1, 101, 500)]])
        self.assertEqual((r["buy"], r["same"], r["same_higher"], r["later"],
                          r["later_higher"], r["dip_later_higher"]), (300, 200, 100, 100, 100, 100))

    def test_self_and_same_tick_do_not_create_round(self):
        r = inst([[(16, 1, 1, 90, 200), (17, 11, 1, 95, 200),
                   (18, 1, 11, 90, 300), (18, 12, 1, 91, 300)]])
        self.assertEqual((r["self_qty"], r["buy"], r["sell"], r["same"]), (200, 300, 500, 0))

    def test_three_days_inclusive_and_fifo(self):
        r = inst([[(16, 1, 11, 97, 200)], [(16, 1, 11, 91, 100)], [],
                  [(16, 11, 1, 94, 100)], [(16, 11, 1, 94, 300)]])
        self.assertEqual((r["later"], r["later_higher"]), (200, 100))

    def test_direction_must_be_unambiguous_for_distinct_accounts(self):
        r = inst([[(16, 1, 11, 100, 100), (16, 1, 12, 100, 100),
                   (16, 2, 1, 100, 200), (17, 2, 3, 100, 100)]])
        self.assertEqual((r["order_ticks"], r["opposed_ticks"]), (2, 1))

    def test_corrupt_trace(self):
        rows = list(trace([[(16, 1, 11, 90, 100)]]))
        for subset in (rows[:-1], rows[:-2]+rows[-1:], rows+rows[-1:]):
            with self.assertRaises(ValueError):
                analyze(iter(subset))
        next(row for row in rows if row["type"] == "trade")["qty"] = 101
        with self.assertRaises(ValueError):
            analyze(iter(rows))

    def test_plan_and_intraday_share_queue_but_auction_is_not_continuous(self):
        rows = list(trace([[(10, 1, 2, 90, 100), (16, 11, 1, 95, 100)]]))
        orders = [row["fact"]["kind"]["Submitted"] for row in rows if row["type"] == "order"]
        orders[0]["motive"] = {"InstitutionPlan": {}}
        orders[2]["motive"] = {"Hot": {}}
        groups = {row["kind"]: row for row in analyze(rows)}
        self.assertEqual(groups["Hot"]["buy"], 100)
        self.assertEqual(groups["Institution"]["opposed_ticks"], 0)
        self.assertEqual(groups["Institution"]["dip_same_higher"], 100)

    def test_invalid_daily_volume_or_missing_tick(self):
        rows = list(trace([[]]))
        with self.assertRaises(ValueError):
            analyze(rows[:10] + rows[11:])
        rows[-2]["bar"]["volume"] += 100
        with self.assertRaises(ValueError):
            analyze(rows)
