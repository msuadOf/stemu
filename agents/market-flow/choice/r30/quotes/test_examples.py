"""抽查纸面明细只选定委托，必须保持原始字段。"""

import unittest
from examples import select


class Examples(unittest.TestCase):
    def test_should_keep_original_order_and_phase(self):
        orders = [
            dict(day=11, order=51, marketable=0, reason="DayEnd"),
            dict(day=11, order=52, marketable=1, reason="Filled"),
            dict(day=11, order=53, marketable="", reason="RetailReview"),
        ]
        picked = select(orders, "isolate", 316, 503, 11, (53, 52))
        self.assertEqual([r["order"] for r in picked], [52, 53])
        self.assertEqual(picked[-1]["marketable"], "")
        self.assertEqual(picked[0]["reason"], "Filled")
        self.assertEqual(picked[0]["arm"], 316)

    def test_other_day_is_not_a_match(self):
        orders = [dict(day=11, order=51)]
        with self.assertRaises(ValueError):
            select(orders, "base", 316, 503, 1, (51,))
        with self.assertRaises(ValueError):
            select(orders, "base", 316, 503, 11, (71,))
        with self.assertRaises(ValueError):
            select(orders + orders, "base", 316, 503, 11, (51,))

    def test_execution_range_is_not_slippage(self):
        from examples import span

        event1 = dict(side="Buy", taker=101, maker=100, price_cents=1219, qty=14800)
        event2 = dict(side="Buy", taker=101, maker=98, price_cents=1287, qty=12500)
        r = span([event1, event2], 101, "Buy", 1287)
        self.assertEqual(
            (r["walk"], r["worst_vs_snapshot"], r["better_qty"]), (68, 0, 14800)
        )
        r = span(
            [
                dict(side="Sell", maker=101, taker=102, price_cents=31442, qty=14500),
                dict(side="Sell", maker=101, taker=103, price_cents=28599, qty=300),
            ],
            101,
            "Sell",
            28599,
        )
        self.assertEqual(
            (r["walk"], r["worst_vs_snapshot"], r["better_qty"]), (2843, 0, 14500)
        )
        with self.assertRaises(ValueError):
            span([event1, event2], 101, "Sell", 1287)
