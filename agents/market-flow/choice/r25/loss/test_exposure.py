"""R25 逐笔交割、真实退出与剩余敞口的极小反例。"""

import unittest
from collections import Counter

from exposure import accounts, cohort, drawdown, compare, describe, validate


class Ledger(unittest.TestCase):
    def test_role_is_not_buy_motive(self):
        lines = [
            "O,1,15,0,N,T,B,600,501",
            "O,1,16,0,S,T,P,120,501,502,15,16,902,1,2",
            "O,1,17,0,B,P,R,80,501,101,17,17,901,3,4",
            "L,1,501,0,0,200,180320,100",
            "L,1,502,0,1,120,108240,120",
        ]
        ledger = accounts(lines)
        self.assertEqual(ledger[1, 501, 0]["T"], 120)
        self.assertEqual(ledger[1, 501, 0]["P"], 80)
        self.assertEqual(ledger[1, 501, 0]["cost"], 180420)
        self.assertEqual(ledger[1, 502, 0]["net"], 108120)

    def test_missing_settlement(self):
        with self.assertRaisesRegex(ValueError, "交割"):
            accounts(["O,1,10,0,A,P,R,120,501,22,1,2,902,1,2"])

    def test_bad_total_or_double_count(self):
        for lines in (
            ["O,1,10,0,A,P,R,120,501,22,1,2,902,1,2", "L,1,501,0,0,120,108241,10"],
            ["L,1,501,0,0,100,90100,8"] * 2,
        ):
            with self.assertRaisesRegex(ValueError, "交割"):
                accounts(lines)

    def test_motive_and_owner_must_agree(self):
        with self.assertRaisesRegex(ValueError, "机构"):
            accounts(["O,1,10,0,A,R,R,120,501,22,1,2,902,1,2"])

    def test_fifo_before_prior_day_and_no_same_day_exit(self):
        # 第 2 日卖出 50 股，只会冲销第 1 日买入。余下 150 股优先占用次日的 201 股卖出。
        days = [
            Counter(buy=200, cost=10001, T=200, T_gross=10000),
            Counter(buy=100, cost=7001, P=100, P_gross=7000, sell=50, net=2501),
            Counter(buy=90, cost=9000, T=90, T_gross=9000, sell=201, net=12059),
        ]
        a, b = cohort(days, [50, 60, 40])
        self.assertEqual(
            (a["eligible"], a["next_sold"], a["next_cost"], a["next_net"]),
            (200, 50, 2501, 2501),
        )
        self.assertEqual(
            (b["eligible"], b["next_sold"], b["next_cost"], b["next_net"]),
            (100, 51, 3571, 3059),
        )
        self.assertEqual((b["open_cost"], b["mark"], b["P_mark"]), (3430, 1960, 4000))
        self.assertEqual(b["loss_exposure"], 49)

    def test_unsold_at_carry_close_is_not_an_exit(self):
        (x,) = cohort(
            [Counter(buy=100, cost=9005, T=100, T_gross=9000), Counter()], [90, 90]
        )
        self.assertIsNone(describe(x)["sold_bp"])
        self.assertEqual(describe(x)["open_bp"], -50000 / 9005)
        self.assertEqual(describe(x)["total_bp"], -50000 / 9005)
        self.assertEqual(describe(x)["T_mark_bp"], 0)

    def test_original_position_not_an_added_lot(self):
        (x,) = cohort(
            [
                Counter(buy=100, cost=9000, T=100, T_gross=9000, sell=100, net=10200),
                Counter(sell=200, net=20000),
            ],
            [90, 50],
        )
        self.assertEqual((x["next_sold"], x["next_net"]), (100, 10000))
        self.assertIsNone(describe(x)["open_bp"])

    def test_down_requires_three_completed_traded_days(self):
        rows = [dict(prev=n + 1, close=n, low=n, qty=12) for n in (15, 14, 13, 12, 11)]
        self.assertEqual(drawdown(rows, 2), None)
        self.assertEqual(drawdown(rows, 3), 13)
        self.assertEqual(drawdown(rows, 4), 12)
        rows[1]["qty"] = 0
        self.assertEqual(drawdown(rows, 4), None)

    def test_common_does_not_use_future_outcome(self):
        a = {
            1: Counter(fall=1, events=1, T=10, broken=1),
            2: Counter(fall=1, events=1, T=100),
        }
        b = {1: Counter(fall=1, events=1, T=5), 2: Counter(events=1, T=55)}
        left, right = compare(a, b, "common")
        self.assertEqual(
            (left["T"], right["T"], left["broken"], right["broken"]), (10, 5, 1, 0)
        )
        self.assertEqual(compare(a, b, "fall")[0]["T"], 110)
        with self.assertRaisesRegex(ValueError, "配对"):
            compare(a, {}, "all")

    def test_anchor_requires_identical_money_not_rounded_return(self):
        row = dict(eligible=400, next_sold=10, next_cost=10001, next_net=10001)
        validate(Counter(row), row)
        with self.assertRaisesRegex(ValueError, "不符"):
            validate(Counter(row), dict(row, next_net=10000))

    def test_repeat_requires_two_real_days_lower_price_and_inventory_growth(self):
        days = [
            Counter(buy=150, T=100, T_gross=2000, P=50, P_gross=1000, cost=3010),
            Counter(buy=200, T=200, T_gross=3600, cost=3605, sell=120, net=2400),
            Counter(buy=300, T=300, T_gross=4800, cost=4805, sell=400, net=6500),
            Counter(),
        ]
        a, b, c = cohort(days, [19, 16, 16, 16])
        self.assertEqual(a["cheaper_rows"], 0)
        self.assertEqual(
            (b["cheaper_rows"], b["cheaper_qty"], b["add_rows"]), (1, 200, 1)
        )
        self.assertEqual(
            (c["cheaper_rows"], c["cheaper_qty"], c["add_rows"]), (1, 300, 0)
        )
        _, y, _ = cohort(days, [20, 16, 16, 16])
        self.assertEqual(y["cheaper_rows"], 0)

    def test_no_mixed_cost_attributed_to_t_strategy(self):
        days = [
            Counter(buy=100, T=100, T_gross=2000, cost=2001),
            Counter(
                buy=200,
                T=100,
                T_gross=1800,
                P=100,
                P_gross=2000,
                cost=3805,
                sell=100,
                net=1700,
            ),
            Counter(sell=100, net=2100),
        ]
        a, b = cohort(days, [19, 18, 20])
        self.assertEqual(
            (a["pure_qty"], a["pure_sold"], a["pure_cost"], a["pure_net"]),
            (100, 100, 2001, 1700),
        )
        self.assertEqual(
            (b["pure_qty"], b["pure_sold"], b["pure_cost"], b["pure_net"]), (0, 0, 0, 0)
        )
        self.assertEqual(describe(a)["pure_bp"], -3010000 / 2001)
        self.assertIsNone(describe(b)["pure_bp"])
