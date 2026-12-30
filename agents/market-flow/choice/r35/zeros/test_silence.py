"""无量不等于没有观察，意愿、试价、到达和真实成交分别核对。"""

import unittest
from silence import (
    classify,
    distance,
    span,
    total_runs,
    add_observer,
    order_stage,
    parse,
)


def sample(**kw):
    row = parse(
        "R31,2853,249,Noise,3,Reduce,BaselinePositioning,-300,3,Reduce,PersonalAnalysis,-300,-300,30580,30581,0,600,30482,0,0,0,1,1,30583,1,30580,30582,-61,0.4"
    )
    return row._replace(**kw)


class Attribution(unittest.TestCase):
    def test_limit(self):
        self.assertEqual(classify(sample()), "reference")
        self.assertEqual(
            classify(sample(reason="BreakEvenRelief", cost=30583, limit=30583)), "cost"
        )
        self.assertEqual(classify(sample(budget=3, limit=30580)), "cross")
        self.assertEqual(classify(sample(bid=0)), "no_other")
        self.assertEqual(classify(sample(quote=30581)), "cage")
        self.assertEqual(
            classify(
                sample(want=400, eligible=400, anchor=30579, quote=30581, limit=30580)
            ),
            "reference",
        )

    def test_priority(self):
        self.assertEqual(classify(sample(pending=1, intents=0)), "keep")
        self.assertEqual(classify(sample(pending=1, intents=0, cancel=1)), "cancel")
        self.assertEqual(
            classify(sample(intents=0, take=0, quote=0, limit=0)), "failed"
        )
        self.assertEqual(classify(sample(take=0, quote=30582)), "wait")
        self.assertEqual(classify(sample(eligible=0, intents=0)), "unavailable")
        self.assertEqual(classify(sample(intents=0)), "size")
        self.assertEqual(classify(sample(want=0, eligible=0, intents=0)), "idle")

    def test_bad_price(self):
        with self.assertRaises(ValueError):
            classify(sample(take=0))
        with self.assertRaises(ValueError):
            classify(sample(limit=30579))

    def test_book(self):
        self.assertEqual(distance("Buy", 30580, 30580, 30581), 1)
        self.assertEqual(distance("Sell", 30581, 30580, 30581), 1)
        self.assertIsNone(distance("Buy", 1, 2, 0))
        self.assertEqual(order_stage("Sell", 30581, 0, 30581), "empty")
        self.assertEqual(order_stage("Sell", 30581, 30580, 30581), "one")
        with self.assertRaises(ValueError):
            order_stage("Sell", 30581, 30581, 30582)

    def test_cage_receipt(self):
        args = ("Buy", 968, 927, 932)
        with self.assertRaises(ValueError):
            order_stage(*args)
        self.assertEqual(order_stage(*args, "PriceCageExceeded"), "rejected")
        with self.assertRaises(ValueError):
            order_stage(*args, "unknown")

    def test_observation(self):
        who = {}
        add_observer(who, 17, 0, 502)
        add_observer(who, 17, 1, 502)
        with self.assertRaises(ValueError):
            add_observer(who, 17, 0, 502)

    def test_boundary(self):
        self.assertFalse(span(15))
        self.assertTrue(span(16))
        self.assertTrue(span(252))
        self.assertFalse(span(255))
        self.assertEqual(
            total_runs([16, 17, 19, 134, 135, 136, 137, 252, 271]), [2, 1, 2, 2, 1, 1]
        )
        with self.assertRaises(ValueError):
            total_runs([16, 16])


class Minute(unittest.TestCase):
    def test_flags(self):
        from silence import flags
        from collections import Counter

        c = Counter(
            retail=3, idle=1, want_buy=2, wait=1, keep=1, buy=1, one=1, retail_orders=1
        )
        state = flags(c, 30000, 30001)
        self.assertEqual(
            (state["no_target"], state["no_new"], state["one_side"], state["penny"]),
            (0, 0, 1, 1),
        )
        self.assertEqual(
            (state["pending_min"], state["guard_min"], state["wait_min"]), (1, 0, 1)
        )
        self.assertEqual(flags(Counter(), 0, 0)["none_arrived"], 1)
        with self.assertRaises(ValueError):
            flags(Counter(retail=1), 0, 0)

    def test_tail(self):
        from silence import describe

        self.assertEqual(describe([1, 1, 1, 1, 1, 1, 1, 1, 2, 3])["p90"], 2)
        self.assertEqual(describe([1, 2])["p50"], 1.5)
        with self.assertRaises(ValueError):
            describe([])


class AttributionDetail(unittest.TestCase):
    def test_reason(self):
        from silence import decision_guard

        self.assertEqual(decision_guard(sample(pending=1, intents=0)), "reference")
        self.assertEqual(
            decision_guard(sample(reason="BreakEvenRelief", cost=30583, limit=30583)),
            "cost",
        )
        self.assertEqual(decision_guard(sample(take=0, quote=0, limit=0)), "failed")
        self.assertEqual(decision_guard(sample(want=0)), "")

    def test_role(self):
        from silence import order_role

        self.assertEqual(order_role(3, None), "R")
        self.assertEqual(order_role(520, {}), "P")
        self.assertEqual(order_role(520, None), "T")
        self.assertEqual(order_role(530, None), "H")
        with self.assertRaises(ValueError):
            order_role(544, None)

    def test_density(self):
        from silence import density

        same = dict(
            minutes=10,
            all_retail=3,
            active_arrivals=2,
            attended=2,
            with_target=2,
            with_new=1,
            retail_sent=1,
        )
        denser = {**same, "all_retail": 7}
        self.assertEqual(density(same, denser)["arrival_ratio"], 2.3333)
        with self.assertRaises(ValueError):
            density(same, {**denser, "minutes": 3})


class PriceLimit(unittest.TestCase):
    def test_sealed(self):
        from silence import sealed

        self.assertEqual(sealed(1100, 0, 900, 1100), "up")
        self.assertEqual(sealed(0, 900, 900, 1100), "down")
        self.assertEqual(sealed(0, 901, 900, 1100), "")
        self.assertEqual(sealed(1099, 1100, 900, 1100), "")
        with self.assertRaises(ValueError):
            sealed(1101, 0, 900, 1100)
