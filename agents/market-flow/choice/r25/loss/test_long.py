"""R25 延长窗口的旧仓、次日可卖、跨日剩余成本。"""

import unittest
from collections import Counter

from exposure import accounts
from follow import lifetime, value


class Follow(unittest.TestCase):
    def test_day_40_no_implicit_extension(self):
        lines = ["O,40,16,0,S,T,R,20,501,31,15,16,902,1,2", "L,40,501,0,0,20,18040,8"]
        with self.assertRaisesRegex(ValueError, "日序"):
            accounts(lines)
        self.assertEqual(accounts(lines, 40)[40, 501, 0]["T"], 20)

    def test_oldest_lot_consumes_sell_first_last_day_new_buy_ignored(self):
        days = [
            Counter(buy=25, cost=2500),
            Counter(buy=100, cost=10001),
            Counter(buy=50, cost=3500, sell=75, net=6000),
            Counter(buy=700, cost=70007, sell=75, net=6000),
        ]
        rows = lifetime(days, 25)
        self.assertEqual(rows[1]["end_qty"], 0)
        self.assertEqual(rows[1]["sold_final"], 100)
        self.assertEqual(rows[1]["net_final"], 8000)
        self.assertEqual(rows[2]["end_qty"], 25)
        self.assertEqual(rows[2]["end_cost"], 1750)
        self.assertEqual(rows[2]["holding"], 100)
        self.assertEqual(rows[3]["holding"], 725)
        self.assertEqual(value(rows[2], 50)["end_pnl"], -500)

    def test_no_intraday_liquidation(self):
        with self.assertRaisesRegex(ValueError, "隔夜"):
            lifetime(
                [
                    Counter(buy=25, cost=2500),
                    Counter(buy=80, cost=4000, sell=26, net=1200),
                ],
                25,
            )

    def test_fees_rounded_by_slice(self):
        days = [Counter(buy=3, cost=10), Counter(sell=1, net=3), Counter(sell=1, net=2)]
        r = lifetime(days, 3)[0]
        self.assertEqual((r["end_qty"], r["end_cost"], r["sold_basis"]), (1, 3, 7))
        self.assertEqual(value(r, 2)["lifetime_pnl"], -3)
