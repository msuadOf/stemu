"""区别首次受理、首次主动成交、首次计划与重复成交。"""

import unittest

from first import classify, read_log, describe
from r20.probe.plans import Snapshot


def plan(t, filled, pid=0, day=1, owner=505, side="Sell", status="Active"):
    return Snapshot(
        day,
        t,
        1,
        owner,
        "ActiveTrader",
        pid,
        t,
        side,
        3000,
        filled,
        3000 - filled,
        status,
        3000 - filled,
    )


def offer(t, q, owner=505, day=1):
    return f"O,{day},{t},1,N,P,S,{q},{owner}"


def sell(t, q, owner=505, day=1, price=990):
    return f"O,{day},{t},1,S,T,P,{q},502,{owner},16,{t},{price},1,{owner * 100 + t}"


class Origin(unittest.TestCase):
    def test_regular_after_fully_filled_is_not_first(self):
        rows = [plan(16, 0), plan(20, 300), plan(21, 500)]
        orders = [offer(20, 300), sell(20, 300), offer(21, 200), sell(21, 200)]
        a, b = classify(rows, read_log(orders))
        self.assertEqual((a.n_day, a.n_plan, a.active_day), (1, 1, 1))
        self.assertEqual((b.n_day, b.n_plan, b.active_day), (2, 2, 2))
        self.assertTrue(b.prev_full)
        self.assertEqual(b.previous, 20)
        self.assertEqual(b.retry, "")

    def test_first_active_can_be_retry_and_passive_precedes_it(self):
        rows = [plan(5, 0), plan(10, 100), plan(22, 400)]
        orders = [
            offer(5, 900),
            "O,1,10,1,A,T,P,100,502,505,7,5,990,2,3",
            "X,A,22,1,505,0,0,990,300",
            offer(22, 300),
            sell(22, 300),
        ]
        a, b = classify(rows, read_log(orders))
        self.assertEqual((a.filled, a.active), (100, []))
        self.assertEqual((b.retry, b.n_day, b.n_plan, b.active_day), ("A", 2, 2, 1))
        self.assertFalse(b.prev_full)

    def test_new_plan_same_day_and_carried_plan(self):
        rows = [
            plan(20, 100, status="Cancelled"),
            plan(23, 100, 1),
            plan(30, 300, 1, day=2),
        ]
        orders = [
            offer(20, 100),
            sell(20, 100),
            offer(23, 100),
            sell(23, 100),
            offer(30, 200, day=2),
            sell(30, 200, day=2),
        ]
        a, b, c = classify(rows, read_log(orders))
        self.assertEqual((b.n_day, b.n_plan), (2, 1))
        self.assertEqual((c.n_day, c.n_plan), (1, 2))

    def test_do_not_mix_owners_or_treat_multi_fill_as_split_orders(self):
        rows = [plan(22, 200), plan(22, 200, owner=510)]
        orders = [
            offer(22, 200),
            sell(22, 100),
            sell(22, 100),
            offer(22, 200, 510),
            sell(22, 200, 510),
        ]
        a, b = classify(rows, read_log(orders))
        self.assertEqual((a.n_day, b.n_day), (1, 1))
        event = describe([a, b], 1000, 990, 400)
        self.assertEqual(event["first_plan"], 2)
        self.assertEqual(event["at_bid"], 2)
        self.assertEqual(event["equal_qty"], 1)
        with self.assertRaises(ValueError):
            describe([a, b], 1000, 990, 399)

    def test_inconsistent_motive_or_plan_is_rejected(self):
        for bad in (
            [offer(22, 300), sell(22, 400)],
            [offer(22, 100), offer(22, 100)],
            [offer(22, 100), sell(22, 100)],
            ["X,A,22,1,505,1,0,990,300", offer(22, 300), sell(22, 300)],
        ):
            with self.assertRaises(ValueError):
                classify([plan(22, 300)], read_log(bad))

    def test_intent_direction_order_and_retry_are_checked(self):
        y = "Y,S,22,1,505,0,ActiveTrader,0,2500,6250,7500"
        orders = [y, offer(22, 100), sell(22, 100)]
        self.assertEqual(
            classify([plan(22, 100)], read_log(orders))[0].style, "ActiveTrader"
        )
        for bad in (
            [y, y],
            [y.replace("ActiveTrader", "Growth")],
            [y.replace("22", "20")],
        ):
            with self.assertRaises(ValueError):
                classify([plan(22, 100)], read_log(bad + orders[1:]))

    def test_event_with_two_of_three_true_first_orders(self):
        from first import summarize

        orders = [
            offer(21, 100, 515),
            sell(21, 100, 515),
            offer(22, 100),
            sell(22, 100),
            offer(22, 100, 510),
            sell(22, 100, 510),
            offer(22, 100, 515),
            sell(22, 100, 515),
        ]
        rows = [
            plan(21, 100, owner=515),
            plan(22, 100),
            plan(22, 100, owner=510),
            plan(22, 200, owner=515),
        ]
        items = classify(rows, read_log(orders))
        row = dict(day=1, ordinal="1/1/2", **describe(items[1:], 991, 990, 300))
        stats = summarize([row])
        self.assertEqual((stats["two_first_plan"], stats["all_first_plan"]), (1, 0))
        self.assertEqual(stats["one_cent_bid"], 1)
        self.assertEqual(stats["one_cent_active"], 1)
        self.assertEqual(stats["median_ordinal"], 1)

    def test_mixed_prices_are_not_all_at_one_cent(self):
        rows = [plan(22, 200), plan(22, 100, owner=510)]
        orders = [
            offer(22, 200),
            sell(22, 100),
            sell(22, 100, price=989),
            offer(22, 100, 510),
            sell(22, 100, 510),
        ]
        event = describe(classify(rows, read_log(orders)), 991, 990, 300)
        self.assertEqual(event["at_bid"], 1)
        self.assertEqual(event["one_cent_active"], 0)

    def test_no_double_count_or_late_sell(self):
        from first import actors

        with self.assertRaises(ValueError):
            actors({"chasing": "2", "chasing_ids": "505/505"})
        with self.assertRaises(ValueError):
            classify([plan(21, 0, status="Cancelled")], read_log([offer(22, 100)]))

    def test_duplicate_snapshots_and_reused_plan_with_different_stock_fail(self):
        a = plan(20, 100)
        b = plan(21, 200)._replace(stock=2)
        for rows in ([a, a], [a, b]):
            with self.assertRaises(ValueError):
                classify(rows, read_log([offer(20, 100), sell(20, 100)]))

    def test_empty_selection_has_no_ordinal(self):
        from first import summarize

        stats = summarize([])
        self.assertEqual(stats["events"], 0)
        self.assertIsNone(stats["median_ordinal"])


class SharedBook(unittest.TestCase):
    def test_duplicate_depth_can_be_claimed_even_with_distinct_speeds(self):
        from first import crowd

        lines = []
        rows = []
        for owner in [505, 510, 515]:
            lines.extend(
                [
                    f"Z,S,22,1,{owner},0,0,3000,500,234,{owner},990,991,400,1,200,990,-3000,3000,200,1",
                    offer(22, 200, owner),
                ]
            )
            if owner != 515:
                lines.append(sell(22, 200, owner))
            rows.append(plan(22, 0 if owner == 515 else 200, owner=owner))
        quotes = {}
        sales = classify(rows, read_log(lines, quotes))
        totals = crowd(sales, quotes, [(1, 22, 1, {505, 510})])
        for k in [
            "same_qty",
            "different_speed",
            "over_depth",
            "partial_group",
            "sync",
            "group_first",
        ]:
            self.assertEqual(totals[k], 1)
        self.assertEqual((totals["cross_qty"], totals["active_qty"]), (600, 400))

    def test_mixed_post_and_cross_not_counted_as_two_sellers_consuming_bid(self):
        from first import crowd

        lines = [
            "Z,S,22,1,505,0,0,3000,500,234,500,990,991,400,1,200,990,-3000,3000,200,1",
            offer(22, 200),
            "Z,S,22,1,510,0,0,3000,500,234,600,990,991,400,1,200,991,-3000,3000,200,0",
            offer(22, 200, 510),
        ]
        rows = [plan(22, 0), plan(22, 0, owner=510)]
        quotes = {}
        sales = classify(rows, read_log(lines, quotes))
        totals = crowd(sales, quotes, [])
        self.assertEqual(
            (totals["multiple"], totals["split"], totals["groups"]), (1, 1, 0)
        )
        for value in ("400,1,200,991", "500,1,200,991"):
            quotes = {}
            logs = [*lines[:2], lines[2].replace("400,1,200,991", value), lines[3]]
            if value.startswith("400"):
                logs[2] = logs[2].replace("510,0,0", "510,1,0")
            with self.assertRaises(ValueError):
                crowd(classify(rows, read_log(logs, quotes)), quotes, [])

    def test_replenished_books_and_ask_orders_do_not_consume_original_bid(self):
        from first import crowd

        lines = [
            "Z,S,22,1,505,0,0,3000,500,234,500,990,992,100,1,100,990,-3000,3000,200,1",
            offer(22, 100),
            sell(22, 100, price=991),
            "Z,S,22,1,510,0,0,3000,500,234,600,990,992,100,1,100,992,-3000,3000,200,0",
            offer(22, 100, 510),
            sell(22, 100, 510, price=992),
        ]
        quotes = {}
        items = classify(
            [plan(22, 100), plan(22, 100, owner=510)], read_log(lines, quotes)
        )
        totals = crowd(items, quotes, [])
        self.assertEqual((totals["raw_excess"], totals["cross_excess"]), (100, 0))
        self.assertEqual((totals["active_qty"], totals["active_at_bid"]), (100, 0))
