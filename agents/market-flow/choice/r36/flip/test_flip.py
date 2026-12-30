"""以有效分母、反向最强项和初选是否跨股为界验证归因。"""

import unittest
from flip import blend, read_inputs, confirm, drivers, classify, parse

LINE = "R31,3334,209,Momentum,3,Add,InsufficientHistory,33500,3,Reduce,PersonalAnalysis,-800,-800,30712,30804,0,1500,30595,0,0,0,1,0,30822,13,33203,33203,-2182,0.85"
# 为手算构造的五分量夹具，用于验证舍入，不是实测归因。
DETAIL = "B36,3334,209,3,33500,-800,0,0,-5000,0,1000,,0,4000,2000,2000,1750,250"


class Attribution(unittest.TestCase):
    def test_episode(self):
        from flip import episode

        rows = [
            dict(tick=t, qty=0, bid=3, ask=4, buy=0, sell=0, prev=4)
            for t in range(16, 253)
        ]
        rows[2].update(qty=500, buy=300, sell=200)
        self.assertEqual(
            episode(rows), dict(prev=4, zero=236, both=237, two=1, shares=500)
        )
        with self.assertRaises(ValueError):
            episode(rows[:-1])
        rows[2]["qty"] = 501
        with self.assertRaises(ValueError):
            episode(rows)

    def test_counts(self):
        from collections import Counter
        from flip import rollup

        c = Counter(
            buys=5,
            sell=2,
            same=1,
            switch=1,
            locked=1,
            unlocked=1,
            Trend=1,
            Fundamental=1,
            posted=1,
        )
        out = rollup({}, c)
        self.assertEqual(
            (out["sell_pct"], out["same_pct"], out["posted_pct"]), (40, 20, 20)
        )
        c["Trend"] = 0
        with self.assertRaises(ValueError):
            rollup({}, c)

    def test_atoms(self):
        from flip import tape

        self.assertEqual(tape(None, -39, 0.0, -0.5954415954415955), (-390, -5954))
        self.assertEqual(tape(0, -39, 0.0, 0.11298701298701298), (-234, 565))
        with self.assertRaises(ValueError):
            tape(1, -39, 0.0, 0.5)

    def test_rounding(self):
        w = (1, 1, 0, 0, 0)
        self.assertEqual(blend((-1, 0, None, None, None), w), 0)
        self.assertEqual(blend((-3, 0, None, None, None), w), -2)
        self.assertEqual(blend((1, None, None, None, None), w), 1)
        self.assertIsNone(blend((None, None, 3, 5, 7), w))

    def test_drivers(self):
        s = (-1000, -1000, 100, None, None)
        w = (100, 100, 100, 0, 0)
        out = drivers(s, w, -1)
        self.assertEqual(out["driver"], "Trend")
        self.assertEqual(out["without_driver"], -450)
        self.assertEqual(out["supported"], 1)
        self.assertEqual(out["score"], -633)

    def test_evidence(self):
        r = parse(LINE)
        x = read_inputs(DETAIL)
        y = confirm(r, x, False)
        self.assertEqual(y["driver"], "Fundamental")
        self.assertEqual(y["without_driver"], 471)
        self.assertEqual(classify(r), "wait")
        with self.assertRaises(ValueError):
            confirm(r._replace(score="-2181"), x, False)
        with self.assertRaises(ValueError):
            confirm(r._replace(owner=37), x, False)
        with self.assertRaises(ValueError):
            confirm(r, read_inputs(DETAIL.replace(",-800,0,0", ",-800,1,0")), False)
        with self.assertRaises(ValueError):
            read_inputs(DETAIL.replace(",4000,", ",3999,"))

    def test_no_change_of_stock_or_t1(self):
        x = read_inputs(DETAIL)
        r = parse(LINE)
        for locked in [
            r._replace(orig=1, motive="Pullback"),
            r._replace(reason="T1Locked", eligible=0, intents=0),
        ]:
            self.assertEqual(confirm(locked, x, True)["changed"], 0)
        with self.assertRaises(ValueError):
            confirm(r, x, True)
        self.assertEqual(
            confirm(
                r._replace(want=33500, eligible=33500),
                read_inputs(DETAIL.replace(",-800,0,0", ",-800,0,1")),
                True,
            )["changed"],
            1,
        )
