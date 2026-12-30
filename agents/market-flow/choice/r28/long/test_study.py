"""R28 长窗交割与报价归因的最小反例。"""

import unittest
from collections import Counter, defaultdict

import study


class TestStudy(unittest.TestCase):
    def test_fills_are_not_submissions(self):
        rows = [
            "O,26,17,0,N,T,S,500,512",
            "O,26,18,0,B,R,T,100,7,512,1,1,3000,3,4",
            "O,26,19,0,S,R,P,200,7,512,1,1,3000,4,5",
            "O,26,20,0,A,R,R,400,7,9,1,1,3000,6,7",
        ]
        self.assertEqual(
            study.sell_legs(rows),
            {(26, 512, 0): Counter(T_sell=100, P_sell=200)},
        )

    def test_buy_today_cannot_back_today_sale(self):
        with self.assertRaisesRegex(ValueError, "隔夜"):
            study.mark(100, 300, 320, Counter(buy=200, sell=200), Counter(T_sell=200))

    def test_sell_source_reconciles_to_delivery(self):
        with self.assertRaisesRegex(ValueError, "卖腿"):
            study.mark(200, 300, 320, Counter(sell=150), Counter(P_sell=100))

    def test_mark_counts_fees_and_carry_once(self):
        holding, pnl = study.mark(
            200,
            300,
            320,
            Counter(buy=10, sell=100, cost=3150, net=30500),
            Counter(T_sell=100),
        )
        self.assertEqual((holding, pnl), (110, 2550))

    def test_windows_reset_peaks(self):
        bars = [(100, 80), (80, 60), (60, 90)]
        path = study.path(bars, 2, 3)
        self.assertEqual(path["drawdown_pct"], 25)
        self.assertEqual(path["origin"], 80)
        self.assertEqual(path["up"], 1)
        self.assertEqual(path["close"], 90)

    def test_single_window_does_not_include_its_last_buy(self):
        days = [
            Counter(
                eligible=100,
                T=100,
                max_next=50,
                next_sold=20,
                mark=800,
                open_cost=900,
                next_cost=205,
                next_net=215,
            ),
            Counter(eligible=500, P=500, max_next=500, next_sold=500),
        ]
        x = study.overnight([days])
        self.assertEqual((x["eligible"], x["next_sold"], x["max_next"]), (100, 20, 50))
        self.assertEqual((x["sold_pct"], x["unexited"], x["total_pnl"]), (20, 80, -90))

    def test_aggregate_excludes_each_security_last_buy(self):
        x = study.overnight(
            [[Counter(), Counter(eligible=10)], [Counter(), Counter(eligible=20)]]
        )
        self.assertIsNone(x["sold_pct"])
        self.assertIsNone(x["total_bp"])

    def test_overnight_ceiling_cannot_transfer_between_accounts(self):
        with self.assertRaisesRegex(ValueError, "可归属"):
            study.overnight(
                [[Counter(eligible=100, T=100, max_next=20, next_sold=30), Counter()]]
            )

    def test_opening_roster_requires_direct_evidence_for_experiments(self):
        lines = [
            f"I,1,{code},{i},Inst,{o},1,1,200,0,,"
            for i, code in enumerate(study.CODES)
            for o in study.stress.OWNERS
        ]
        ledger = defaultdict(Counter)
        ledger[1, 512, 0].update(buy=100, sell=50)
        self.assertEqual(study.holdings(lines, ledger, False)[512, 0], 150)
        with self.assertRaisesRegex(ValueError, "开局持股"):
            study.holdings(lines, ledger, True)

    def test_plan_holdings_include_same_tick_fills_only(self):
        trades = [
            "O,1,10,0,A,R,T,100,7,512,1,1,3000,3,4",
            "O,2,15,0,B,T,R,200,512,7,1,1,3100,5,6",
        ]
        rows = [
            dict(day=1, tick=10, stock=0, owner=512, held=100),
            dict(day=2, tick=14, stock=0, owner=512, held=100),
            dict(day=2, tick=15, stock=0, owner=512, held=300),
        ]
        self.assertEqual(study.verify_plans({(512, 0): 200}, trades, rows), 3)
        rows[1]["held"] = 200
        with self.assertRaisesRegex(ValueError, "计划持仓"):
            study.verify_plans({(512, 0): 200}, trades, rows)

    def test_prices_are_never_added_across_stocks(self):
        books = defaultdict(Counter)
        bars = {code: [(100, 100)] * 40 for code in study.CODES}
        books["000812", 25].update(touch=1, position_pnl=-400)
        books["600610", 26].update(touch=1, position_pnl=100)
        rows = study.windows(books, bars)
        all_stocks = [r for r in rows if r["code"] == "all"]
        self.assertTrue(all(r["close"] is None for r in all_stocks))
        self.assertEqual([r["touch"] for r in all_stocks], [1, 1, 2])
        self.assertEqual([r["position_pnl"] for r in all_stocks], [-400, 100, -300])

    def test_bad_reference_price_is_not_a_rebound(self):
        with self.assertRaisesRegex(ValueError, "前收"):
            study.path([(100, 80), (70, 80)], 2, 2)


if __name__ == "__main__":
    unittest.main()
