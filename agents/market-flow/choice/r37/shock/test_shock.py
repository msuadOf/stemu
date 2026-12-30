"""边界来自 R36 的 2001 原价第 2 日，同时覆盖单边盘口和送达反转。"""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from shock import attribution, floor, parse, read, summarize


class Tests(unittest.TestCase):
    def test_steps(self):
        self.assertEqual(floor(2867, 3227, 3208, 0.4), 3204)
        self.assertEqual(floor(2867, 3227, 0, 0.4), 3223)
        self.assertEqual(floor(3207, 3227, 3208, 0.4), 3207)
        self.assertEqual(floor(3227, 3226, 3228, 0.4), 3227)
        self.assertEqual(floor(28670, 32270, 32080, 1), 32032)
        with self.assertRaises(ValueError):
            floor(3210, 0, 0, 0.4)

    def test_old_adapt(self):
        row = parse(
            "R31,329,230,Noise,2,Reduce,PositionRisk,-19300,2,Reduce,PositionRisk,-19300,-19300,2867,3208,265,38499,4131,0,0,0,1,1,3227,1,2867,2867,-3806,0.4"
        )
        snap = 2867, 3208, 0.16167664670658682, 3227, 3227
        urge = 0.28788776983180875
        self.assertEqual(attribution("wait_adapt", 2001, row, urge, snap), "extra")
        self.assertEqual(
            attribution("wait_budget", 2001, row._replace(take=0), urge, snap),
            "passive",
        )
        with self.assertRaises(ValueError):
            attribution("wait_budget", 2001, row, urge, snap)
        self.assertEqual(attribution("wait_budget", 2001, row, urge, None), "unknown")
        self.assertEqual(attribution("wait_budget", 2001, row, None, None), "plain")

    def test_seller_vs_buy_and_gap(self):
        # 相邻成交下跌也可能是买方打到下移后的卖一，不能据此判成主动卖出。
        falls = [
            dict(
                side="B",
                aggressor="R",
                prior=1000,
                price=950,
                kind="later",
                attribution="other",
            ),
            dict(
                side="S",
                aggressor="R",
                prior=1001,
                price=951,
                kind="sweep",
                attribution="extra",
            ),
        ]
        n = summarize(falls)
        self.assertEqual(
            (n["sell_R"], n["down500"], n["buy"], n["extra"], n["sweep"]),
            (1, 1, 1, 1, 1),
        )

    def test_protected_order_fills_on_next_tick(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            p = root / "cost_wait/arm-16"
            p.mkdir(parents=True)
            (p / "2001.log").write_text(
                "H31,329,526,2,20,3314,3227,3227,0,2867,3208,2500,2600,3227,4169,2779,3272,2810,5.238830004585588,0.16167664670658682,0,30203,30203,4419,0,0,0\n"
                "R31,329,230,Noise,2,Reduce,PositionRisk,-19300,2,Reduce,PositionRisk,-19300,-19300,2867,3208,265,38499,4131,0,0,0,1,1,3227,1,2867,3204,-3806,0.4\n"
                'F31,2,74,{"Submitted":{"motive":{"Retail":{"style":"Noise","action":"Reduce","reason":"PositionRisk"}},"order":8589937956,"account":"230","code":2,"side":"Sell","qty":"600"}}\n'
                "O,2,75,2,B,R,R,400,267,230,75,74,3204,8589937959,8589937956\n"
            )
            n, _ = read((root, "cost_wait", 16, 2001, []))
            self.assertEqual(
                [
                    n[x]
                    for x in (
                        "cross",
                        "projected",
                        "blocked",
                        "filled",
                        "active",
                        "later",
                    )
                ],
                [1, 1, 1, 1, 0, 1],
            )

    def test_reprice_after_unfilled_order_is_same_day_only(self):
        from shock import retry
        from collections import Counter

        n, history = Counter(), {}
        retry(n, history, 329, 230, 2, 3204, True, False)
        retry(n, history, 333, 230, 1, 2999, False, True)
        retry(n, history, 334, 230, 2, 3200, False, True)
        retry(n, history, 335, 230, 2, 3180, True, False)
        retry(n, history, 591, 230, 2, 3100, False, True)
        self.assertEqual((n["retry"], n["lower"], n["lower_fill"]), (1, 1, 1))
