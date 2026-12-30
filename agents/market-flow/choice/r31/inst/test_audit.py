"""只核对机构轨迹的观察和归因，不向模拟写回订单。"""

import unittest

from inspect_inst import confirmation, next_order, reverse, split_cycle


class AuditTests(unittest.TestCase):
    def test_changed_level_and_wait(self):
        row = dict(
            tick=21,
            start=16,
            side="Sell",
            old=0,
            size=0,
            target=999,
            qty=500,
            price=1000,
            depth=500,
            score=-100,
            guard=998,
            better=1,
            ready=1,
            order=87,
        )
        self.assertTrue(confirmation(row, (20, 87)))
        for last in (None, (21, 87), (16, 87), (20, 99)):
            with self.assertRaises(ValueError):
                confirmation(row, last)
        for bad in [
            dict(size=600, old=999),
            dict(depth=400),
            dict(score=100),
            dict(price=1001),
            dict(guard=1000),
            dict(tick=20),
            dict(better=0),
            dict(ready=0),
        ]:
            with self.assertRaises(ValueError):
                confirmation(row | bad, (19, 87))
        self.assertTrue(
            confirmation(
                row | dict(side="Buy", score=100, old=1001, price=998, guard=999),
                (20, 87),
            )
        )
        self.assertFalse(
            confirmation(row | dict(old=999, size=500, better=0, ready=0), (20, 87))
        )
        self.assertFalse(confirmation(row | dict(old=999, size=450, ready=0), None))

    def test_replacement(self):
        old = dict(tick=20, owner=525, plan=48, stock=3, side="Sell")
        right = old | dict(tick=22)
        wrong = [
            old | dict(tick=21) | item
            for item in [
                dict(plan=49),
                dict(owner=520),
                dict(stock=4),
                dict(side="Buy"),
            ]
        ]
        self.assertIsNone(next_order(old, [old, *wrong]))
        self.assertEqual(next_order(old, [right, *wrong, old | dict(tick=25)]), right)

    def test_counterfactual(self):
        values = [None, -3000, None, 0, None]
        weights = [0, 8000, 0, 2000, 0]
        self.assertEqual(reverse(values, weights, 0, -500, -2400, 2000), (1, 0, 0, 1))
        self.assertEqual(reverse(values, weights, 0, -500, -2400, 3000), (0, 0, 0, 0))
        with self.assertRaises(ValueError):
            reverse(values, weights, 0, -500, -2500, 2000)
        with self.assertRaises(ValueError):
            reverse(values, weights, 0, 500, -2400, 2000)

    def test_no_look_ahead(self):
        self.assertEqual(split_cycle(dict(exit_tick=250, entry_tick=505)), (1, 1))
        self.assertEqual(split_cycle(dict(exit_tick=250, entry_tick=506)), (1, 0))
        self.assertEqual(split_cycle(dict(exit_tick=250, entry_tick=0)), (1, 0))
        self.assertEqual(split_cycle(dict(exit_tick=6121, entry_tick=6375)), (0, 0))
        for tick in (249, 250, 6376):
            with self.assertRaises(ValueError):
                split_cycle(dict(exit_tick=250, entry_tick=tick))

    def test_execution_side_is_not_taker_role(self):
        import json
        from collections import defaultdict
        from inspect_inst import fact

        orders, series = {}, defaultdict(list)
        sell = dict(
            order=42,
            account="520",
            plan=dict(owner="520", sequence="10"),
            motive={"InstitutionPlan": {}},
            code=3,
            side="Sell",
            qty="400",
        )
        buy = dict(
            order=45,
            account="525",
            plan=dict(owner="525", sequence="0"),
            motive={"InstitutionPlan": {}},
            code=3,
            side="Buy",
            qty="400",
        )

        def emit(t, name, record):
            fact(f"F31,4,{t}," + json.dumps({name: record}), orders, series)

        emit(18, "Submitted", buy)
        emit(20, "Submitted", sell)
        emit(
            20,
            "Execution",
            dict(code=3, maker=42, taker=45, side="Sell", qty="200", price_cents="900"),
        )
        self.assertEqual((orders[42]["active"], orders[45]["active"]), (200, 0))
        with self.assertRaises(ValueError):
            emit(
                20,
                "Execution",
                dict(
                    code=3,
                    maker=45,
                    taker=42,
                    side="Sell",
                    qty="200",
                    price_cents="900",
                ),
            )
        emit(
            21,
            "Terminated",
            dict(code=3, account="520", order=42, qty="200", reason="Voluntary"),
        )
        with self.assertRaises(ValueError):
            emit(
                22,
                "Terminated",
                dict(code=3, account="520", order=42, qty="200", reason="Voluntary"),
            )

    def test_cannot_double_count_own_plan(self):
        from inspect_inst import check_submissions

        plan = dict(stock=2, owner=525, plan=0, tick=16, qty=300, side="Buy")
        check_submissions([plan], [(16, 2, 525, 300, "Buy")])
        with self.assertRaises(ValueError):
            check_submissions([plan], [(16, 2, 525, 300, "Sell")])
        for duplicates in ([], [plan, plan]):
            with self.assertRaises(ValueError):
                check_submissions(duplicates, [(16, 2, 525, 300, "Buy")])

    def test_plan_and_queue_price_match(self):
        from inspect_inst import verify_queue

        row = dict(
            tick=22,
            order=11,
            price=1000,
            stock=3,
            plan=5,
            owner=520,
            qty=500,
            side="Buy",
            start=16,
        )
        ticket = dict(row, tick=16)
        verify_queue(row, ticket, {11: 1000})
        with self.assertRaises(ValueError):
            verify_queue(row, ticket, {11: 1001})
        for key in ("owner", "side", "plan", "stock", "qty", "tick"):
            with self.assertRaises(ValueError):
                verify_queue(row, ticket | {key: 1024}, {11: 1000})

    def test_prefix_includes_intervening_orders(self):
        from inspect_inst import prefix
        from io import BytesIO

        x = b"F31,11,19,request\nIC31,2570,3,0,0\nF31,11,20,release\nIC31,2571,3,1,0\n"
        y = x.replace(b",0\n", b",1\n")
        self.assertEqual(prefix(BytesIO(x), BytesIO(y)), (2571, 4))
        for bad in (y.replace(b"release", b"released"), y[:-3], x):
            with self.assertRaises(ValueError):
                prefix(BytesIO(x), BytesIO(bad))
