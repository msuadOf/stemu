"""核对散户在决定、复核旧单、提交与成交各阶段的独立证据。"""

import unittest
from retail import parse, classify, guard, jump, Episode

BASE = "R31,16,23,DipBuyer,3,TryBuy,Pullback,100,3,TryBuy,PersonalAnalysis,100,100,20002,20003,0,0,0,0,0,0,1,1,20000,1,20003,20001,154,0.5"


class TestRetail(unittest.TestCase):
    def test_guard_bound(self):
        r = parse(BASE)
        self.assertEqual(guard(r, "base"), "reference")
        self.assertEqual(guard(r._replace(budget=6, limit=20003), "guard"), "cross")
        self.assertEqual(guard(r._replace(ask=0), "base"), "empty")
        with self.assertRaises(ValueError):
            guard(r._replace(limit=20003), "base")
        with self.assertRaises(ValueError):
            guard(r, "guard")

    def test_cost_and_review(self):
        r = parse(BASE)._replace(
            reason="TakeProfit",
            action="Reduce",
            want=-100,
            eligible=-100,
            held=100,
            cost=20004,
            quote=20002,
            limit=20004,
        )
        self.assertEqual(guard(r, "base"), "cost")
        self.assertEqual(guard(r._replace(cost=20000, limit=20002), "base"), "cross")
        self.assertEqual(classify(r), "cost")
        self.assertEqual(classify(r._replace(pending=1)), "keep")
        self.assertEqual(classify(r._replace(pending=1, cancel=1)), "cancel")

    def test_reversal(self):
        r = parse(BASE)
        self.assertEqual(jump(r, r._replace(tick=18, want=-100), False)["flip"], 1)
        self.assertEqual(jump(r, r._replace(tick=18, want=-100), True)["flip"], 0)
        self.assertEqual(
            jump(r, r._replace(tick=18, code=1, want=-100), False)["changed"], 1
        )
        self.assertEqual(jump(r, r._replace(tick=32, want=-100), False)["flip"], 0)
        self.assertEqual(
            jump(r._replace(tick=135), r._replace(tick=136, want=-100), False)["pair"],
            0,
        )
        with self.assertRaises(ValueError):
            jump(r, r, False)

    def test_execution(self):
        r = parse(BASE)._replace(reason="Momentum", quote=20003, limit=20003)
        e = Episode(r)
        e.submit(11, 100, "Buy")
        e.fill(11, 16, 30, "Buy")
        e.fill(11, 18, 20, "Sell")
        self.assertEqual((e.active, e.passive, e.auction), (30, 20, 0))
        with self.assertRaises(ValueError):
            e.fill(11, 19, 20, "Buy")
        with self.assertRaises(ValueError):
            e.terminate(11, 51)
        e.terminate(11, 50)
        self.assertTrue(e.complete())
        with self.assertRaises(ValueError):
            e.fill(11, 20, 20, None)
        with self.assertRaises(ValueError):
            e.submit(12, 100, "Sell")

    def test_malformed(self):
        for text in [
            BASE + ",",
            BASE.replace("R31", "R30"),
            BASE.replace("20003,0", "20002,0"),
            BASE.replace(
                "TryBuy,PersonalAnalysis,100,100", "TryBuy,PersonalAnalysis,100,-100"
            ),
        ]:
            with self.assertRaises(ValueError):
                parse(text)

    def test_counts_and_clock(self):
        from retail import counts

        r = parse(BASE)
        v = counts(Episode(r), "base")
        self.assertEqual((v["refused"], v["ref_ok"], v["reference"]), (1, 1, 1))
        r = r._replace(ask=20100, quote=20100, bid=20099)
        v = counts(Episode(r), "base")
        self.assertEqual((v["refused"], v["ref_ok"]), (1, 0))
        r = r._replace(cancel=1, pending=1, intents=0)
        v = counts(Episode(r), "base")
        self.assertEqual((v["refused"], v["cancel"]), (0, 1))

    def test_matching(self):
        from retail import changing
        import collections

        r = parse(BASE)
        a = Episode(r)
        b = Episode(r._replace(tick=18, want=-100))
        c = Episode(r._replace(tick=21, want=100))
        stats = changing([a, b, c], collections.defaultdict(set, {(23, 3): {19}}))
        self.assertEqual(stats[18, 23]["flip"], 1)
        self.assertEqual(stats[21, 23]["flip"], 0)

    def test_shuffled_control(self):
        from retail import comparison

        r = parse(BASE)
        events = [
            r,
            r._replace(tick=17),
            r._replace(tick=18, code=1),
            r._replace(tick=136),
        ]
        result = comparison(events)
        self.assertEqual(result["pairs"], 2)
        self.assertEqual(result["switches"], 1)
        self.assertAlmostEqual(result["expected"], 4 / 3)
        self.assertEqual(comparison([r])["pairs"], 0)

    def test_signal_direction(self):
        from retail import signal

        r = parse(BASE)
        self.assertEqual(signal(r._replace(delta=-100))["from_sell"], 1)
        self.assertEqual(signal(r._replace(orig=2))["other_stock"], 1)
        self.assertEqual(signal(r._replace(want=0))["no_target"], 1)
        with self.assertRaises(ValueError):
            signal(r._replace(delta=-100, score="-1000"))

    def test_opening_profile(self):
        from retail import first_tick

        e = Episode(parse(BASE)._replace(tick=1, delta=-200))
        e.submit(15, 100, "Buy")
        e.fill(15, 10, 100, None)
        self.assertEqual(first_tick(e)["auction_qty"], 100)
        self.assertEqual(first_tick(e)["from_sell"], 1)
        self.assertEqual(first_tick(Episode(parse(BASE))), {})

    def test_intent_vs_execution(self):
        from retail import counts

        row = parse(BASE)._replace(budget=6, limit=20003)
        e = Episode(row)
        e.submit(4, 100, "Buy")
        e.fill(4, 30, 100, "Sell")
        self.assertEqual(counts(e, "guard")["cross_rest"], 1)
        self.assertEqual(counts(e, "guard")["cross_active"], 0)
