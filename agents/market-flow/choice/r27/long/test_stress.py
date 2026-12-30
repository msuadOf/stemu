from collections import Counter
import unittest
from stress import (
    book_window,
    buyer_mix,
    holding_pnl,
    order_flow,
    validate_orders,
    cuts,
)


class Stress(unittest.TestCase):
    def test_zero_participants_has_no_share(self):
        x = buyer_mix({501: 0, 512: 0})
        self.assertEqual(x["buyers"], 0)
        for name in ("leader", "top_pct", "hhi", "share512_pct"):
            self.assertIsNone(x[name])

    def test_rank_real_buys_with_ties(self):
        x = buyer_mix({501: 300, 512: 300, 517: 0})
        self.assertEqual(x["leader"], "501+512")
        self.assertEqual(x["hhi"], 0.5)
        self.assertEqual(x["buyers"], 2)
        self.assertEqual(x["share512_pct"], 50)

    def test_wrong_mix_is_rejected(self):
        for x in [{512: -1}, {501: 100}, {512: 100, 7: 300}]:
            with self.assertRaises(ValueError):
                buyer_mix(x)

    def test_orders_use_tickets_mean_and_distinguish_auction(self):
        flow = order_flow(
            Counter(tickets=3, accepted=900, filled=700, auction=200, active=300)
        )
        self.assertEqual(flow["passive"], 200)
        self.assertEqual(flow["avg_size"], 300)
        self.assertAlmostEqual(flow["fill_pct"], 70000 / 900)
        self.assertIsNone(order_flow(Counter())["avg_size"])

    def test_reject_impossible_flow(self):
        for x in [
            dict(tickets=1, accepted=100, filled=101),
            dict(tickets=1, accepted=100, filled=90, active=70, auction=30),
            dict(tickets=2),
            dict(accepted=200),
            dict(tickets=1, accepted=200, active=-2),
        ]:
            with self.assertRaises(ValueError):
                order_flow(Counter(x))

    def test_end_mark_includes_old_holdings_and_net_cash(self):
        self.assertEqual(holding_pnl(200, 300, 1000, 900, 180100, 79900), -30200)

    def test_untraded_days_break_a_limit_streak(self):
        rows = [
            Counter(
                days=1,
                touch=i in (1, 2, 4),
                no_trade=i == 3,
                qty=0 if i == 3 else 1,
                missing_bid=i,
                accepted=100 if i == 2 else 0,
            )
            for i in range(1, 6)
        ]
        x = book_window(rows)
        self.assertEqual(
            (x["touch"], x["streak"], x["no_bid_ticket_streak"]), (3, 2, 3)
        )
        self.assertEqual(x["missing_bid"], 15)
        self.assertEqual(x["no_trade"], 1)

    def test_bid_missing_streak_is_ticket_specific(self):
        x = book_window([Counter(days=1, accepted=100, missing_bid=237)])
        self.assertEqual(x["no_bid_ticket_streak"], 0)

    def test_day_40_has_to_match_t_buy_too(self):
        ledger = {(d, 512, 0): Counter(T=0) for d in range(1, 41)}
        deals = {(40, 512): Counter(tickets=1, accepted=200, filled=100)}
        with self.assertRaises(ValueError):
            validate_orders(ledger, deals, [512])

    def test_cut_keeps_last_buy_out_of_next_day_denominator(self):
        rows = [Counter() for _ in range(40)]
        rows[38].update(
            holding=500,
            eligible=500,
            T=500,
            next_sold=200,
            next_cost=20000,
            next_net=19950,
            sold_final=200,
            sold_basis=20000,
            net_final=19950,
            end_qty=300,
            end_cost=30000,
            open_cost=30000,
            mark=27000,
        )
        rows[39].update(day_sell=200, holding=400, end_qty=100, end_cost=9001)
        x = cuts([rows], [100] * 39 + [90])
        self.assertEqual(x["next_sold"], 200)
        self.assertEqual(x["eligible"], 500)
        self.assertEqual(x["end_qty"], 300)
        self.assertEqual(x["end_pnl"], -3000)
        self.assertEqual(x["bought_through40"], 600)
        self.assertEqual(x["pnl_through40"], -3051)
        self.assertEqual(x["min_exit"], 200)
        self.assertEqual(x["max_exit"], 200)

    def test_cannot_assign_next_day_sale_to_another_owner(self):
        a, b = ([Counter() for _ in range(40)] for _ in range(2))
        a[38].update(
            eligible=100,
            holding=100,
            end_qty=100,
            end_cost=10000,
            open_cost=10000,
            mark=10000,
            T=100,
        )
        a[39].update(holding=100)
        for r in b[24:39]:
            r.update(holding=100)
        b[39].update(day_sell=100)
        x = cuts([a, b], [100] * 40)
        self.assertEqual(x["max_next"], 0)
        self.assertEqual(x["max_exit"], 0)

    def test_no_next_lookahead(self):
        with self.assertRaises(ValueError):
            cuts([[Counter() for _ in range(39)]], [100] * 40)

    def test_marked_drawdown_includes_starting_price_and_rebound(self):
        from stress import price_path

        x = price_path(100, [80, 75, 120, 70, 70, 65])
        self.assertEqual(x["down"], 4)
        self.assertEqual(x["up"], 1)
        self.assertEqual(x["longest_down"], 2)
        self.assertEqual(x["return_pct"], -35)
        self.assertAlmostEqual(x["drawdown_pct"], 100 * 55 / 120)
        self.assertEqual(price_path(100, [60])["drawdown_pct"], 40)

    def test_incomplete_price_history_is_an_error(self):
        from stress import price_path

        for origin, prices in ((0, [10]), (10, []), (10, [0]), (10, [11, -3])):
            with self.assertRaises(ValueError):
                price_path(origin, prices)

    def test_mismatched_total_holdings_fail(self):
        rows = [Counter() for _ in range(40)]
        rows[-1].update(holding=100)
        with self.assertRaises(ValueError):
            cuts([rows], [100] * 40)

    def test_new_lot_exit_must_be_backed_by_true_sales(self):
        rows = [Counter() for _ in range(40)]
        rows[38].update(holding=100, eligible=100, T=100, sold_final=100)
        rows[39].update(holding=100)
        with self.assertRaises(ValueError):
            cuts([rows], [100] * 40)

    def test_self_buys_not_counted_as_institutional_support(self):
        from stress import other_accounts

        records = ["O,1,1,0,N,T,B,100,512", "O,1,2,0,S,T,T,100,512,512,1,2,1000,1,2"]
        with self.assertRaises(ValueError):
            list(other_accounts(records))
        rows = [records[0], records[1].replace(",512,512,", ",512,515,")]
        self.assertEqual(list(other_accounts(rows)), rows)

    def test_initial_shares_recovered_without_using_today_buys(self):
        from stress import opening

        days = [Counter(holding=1000, eligible=400, day_sell=70)]
        self.assertEqual(opening(days), 670)
        self.assertEqual(opening([Counter(holding=100, eligible=100)]), 0)
        with self.assertRaises(ValueError):
            opening([Counter(holding=100, eligible=200, day_sell=400)])

    def test_stock_0_initial_records_checked_for_tampering(self):
        from stress import crosscheck

        reference = {512: 1000, 515: 0}
        crosscheck(reference, {"J27,512,0,1000", "J27,515,0,0", "J27,512,1,50"})
        for observed in [
            [],
            ["J,16,520,2,2,8589934623,24300"],
            ["J27,512,0,1000", "J27,515,0,10"],
            ["J27,512,0,1000"],
            ["J27,512,0,1000", "J27,512,0,1000", "J27,515,0,0"],
            ["J27,512,1,10"],
        ]:
            with self.assertRaises(ValueError):
                crosscheck(reference, observed)

    def test_prior_buy_motive_and_selling_reconstruct_inventory(self):
        from stress import prehistory

        rows = [Counter(holding=200) for _ in range(25)]
        rows[0].update(day_sell=50, eligible=150, T=100, P=50)
        for row in rows[20:]:
            row["holding"] = 300
        rows[20].update(day_sell=50, eligible=150, T=50, P=100)
        x = prehistory([rows])
        self.assertEqual(
            (x["early_t"], x["early_p"], x["early_sell"], x["holding20"]),
            (100, 50, 50, 200),
        )
        self.assertEqual(
            (x["middle_t"], x["middle_p"], x["middle_sell"]), (50, 100, 50)
        )
        rows[10]["P"] = 100
        with self.assertRaises(ValueError):
            prehistory([rows])
