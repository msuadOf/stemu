"""追踪实际委托时必须区分旧单、当拍新报和次次观察。"""

import unittest
from follow import next_child, same, from_day, parse


class FollowTests(unittest.TestCase):
    def test_skip_unrelated(self):
        events = [
            dict(t=20, side="Sell", plan=24),
            dict(t=23, side="Buy", plan=10),
            dict(t=24, side="Sell", plan=11),
            dict(t=39, side="Sell", plan=10),
        ]
        self.assertEqual(next_child(events, 22, "Sell", 10)["t"], 39)
        self.assertIsNone(next_child(events, 40, "Sell", 10))
        self.assertIsNone(next_child(events, 39, "Sell", 10))

    def test_plan_scope(self):
        left = dict(side="Buy", plan=3, owner=511, px=1200, qty=100)
        self.assertTrue(same(left, left))
        for k, v in zip(left.keys(), ["Sell", 2, 512, 1199, 200]):
            self.assertFalse(same(left, {**left, k: v}))

    def test_tick_order(self):
        self.assertEqual(from_day(11, 16), 2566)
        self.assertEqual(from_day(24, 16), 5881)
        with self.assertRaises(ValueError):
            from_day(1, 256)

    def test_duplicate(self):
        with self.assertRaises(ValueError):
            parse(["C30N,2566,513", "C30N,2566,513"])

    def test_visit_retains_opening_and_closing(self):
        rows = [
            f"P29,{t},3,501,Growth,-3400,ready,2000,300,Sell,active,1"
            for t in (252, 255, 256)
        ]
        table, *_ = parse(rows)
        self.assertEqual(list(table["visits"]), [(252, 501), (255, 501), (256, 501)])
        self.assertEqual(list(table["P29"]), [(252, 501)])

    def test_first_taker_and_price_walk(self):
        rows = [
            'F30,1,22,{"Execution":{"code":3,"maker":61,"taker":59,"side":"Sell","qty":"100","price_cents":"2128"}}',
            'F30,1,22,{"Execution":{"code":3,"maker":61,"taker":60,"side":"Sell","qty":"300","price_cents":"2126"}}',
            'F30,1,22,{"Execution":{"code":3,"maker":62,"taker":64,"side":"Buy","qty":"100","price_cents":"2129"}}',
            'F30,2,10,{"Execution":{"code":3,"maker":65,"taker":68,"side":null,"qty":"100","price_cents":"2129"}}',
        ]
        table, *_, first = parse(rows)
        self.assertEqual(first[61], (22, 2128))
        self.assertEqual(table["first_aggressor"], {1: 61, 2: None})
        self.assertEqual(table["prices"][61], {2128, 2126})
        self.assertEqual(table["prices"][64], {2129})
        self.assertNotIn(59, table["prices"])
        self.assertNotIn(68, table["prices"])

    def test_same_book_for_all_three_actors(self):
        from follow import tally

        inputs = [
            "P29,2569,3,515,Growth,-3012,ready,2000,300,Sell,active,1",
            "C30T,2569,515,30214,30215,30228,30228,30228,30228,30228,0,0,1,0,0,500,500,100",
            "C30P,2569,515,Sell,Normal,child,30214,30215,0,-5132",
            "C30R,2569,379,Momentum,Reduce,PersonalAnalysis,-1400,-1400,30214,30215,0,0,0.212137,0.35335,30216,30214,30215,30267,1",
            "C30R,2569,380,Momentum,Reduce,PersonalAnalysis,-1400,-1400,0,1,0,0,0.212137,0.35335,30216,30214,30215,30267,1",
        ]
        table, emitted, *_ = parse(inputs)
        summary = tally(table, emitted, {})[11]
        for key in (
            "t_one",
            "t_one_flat",
            "p_one",
            "p_one_child",
            "r_one_desired",
            "r_one_taker",
            "r_one_guard",
        ):
            self.assertEqual(summary[key], 1, key)
        self.assertEqual(summary["r_one_willing"], 0)
        self.assertEqual(summary["r_one"], 1)
        self.assertEqual(summary["r_observed"], 2)

    def test_intraday_crosses_are_organised_by_order(self):
        from follow import sweeps

        rows = [
            'F30,1,22,{"Execution":{"code":3,"maker":61,"taker":59,"side":"Sell","qty":"100","price_cents":"2128"}}',
            'F30,1,22,{"Execution":{"code":3,"maker":61,"taker":60,"side":"Sell","qty":"300","price_cents":"2126"}}',
            'F30,1,22,{"Execution":{"code":3,"maker":62,"taker":64,"side":"Buy","qty":"100","price_cents":"2129"}}',
        ]
        table, *_ = parse(rows)
        tape = {
            61: dict(t=22, owner=42, aggressive=400),
            59: dict(t=18, owner=57, aggressive=0),
            60: dict(t=21, owner=60, aggressive=0),
            62: dict(t=22, owner=96, aggressive=0),
            64: dict(t=22, owner=96, aggressive=100),
        }
        report = sweeps(table, tape)[1]
        self.assertEqual(report["active_orders"], 2)
        self.assertEqual(report["cross_levels"], 1)
        self.assertEqual(report["self_shares"], 100)
        self.assertEqual(report["widest"], 2)
        self.assertEqual(report["cross_shares"], 500)
        tape[64]["aggressive"] = 200
        with self.assertRaises(ValueError):
            sweeps(table, tape)
