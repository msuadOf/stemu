"""仅从零成交日完整委托生命周期复原观察时的可见订单。"""

import unittest
from gates import inspect, classify, visible, STAGES


class GatesTests(unittest.TestCase):
    def setUp(self):
        self.mine = dict(
            owner=515,
            side="Sell",
            px=30215,
            qty=3400,
            order=1,
            t=16,
            closed=255,
            reason="DayEnd",
            source="P",
            remaining=3400,
        )
        self.buy = {
            **self.mine,
            "owner": 513,
            "side": "Buy",
            "order": 2,
            "px": 30214,
            "source": "T",
        }
        self.other = {**self.mine, "owner": 525, "order": 3}
        self.rows = [self.mine, self.buy, self.other]
        self.p = dict(side="Sell", urgency="Normal", why="child", bid=30214, ask=30215)
        self.proof = ("-1000", "Sell", "active", 1)

    def test_snapshot_not_desk_entry(self):
        events = [
            *self.rows,
            {**self.mine, "t": 18, "order": 4},
            {**self.other, "order": 5, "closed": 17},
            {**self.other, "order": 6, "closed": 18, "reason": "Voluntary"},
        ]
        self.assertEqual([x["order"] for x in visible(events, 18)], [1, 2, 3, 6])
        with self.assertRaises(ValueError):
            visible([{**self.mine, "remaining": 3200}], 18)

    def test_score_and_competition(self):
        self.assertEqual(inspect(self.p, self.proof, 515, self.rows, False), "safe")
        self.assertEqual(inspect(self.p, self.proof, 515, self.rows, True), "eligible")
        self.assertEqual(
            inspect(self.p, ("17", "Sell", "active", 1), 515, self.rows, False),
            "narrow",
        )
        self.assertEqual(
            inspect(self.p, self.proof, 515, self.rows[:2], False), "unique"
        )
        self.assertEqual(
            inspect(
                self.p,
                self.proof,
                515,
                [*self.rows, {**self.mine, "source": "T"}],
                False,
            ),
            "front",
        )
        with self.assertRaises(ValueError):
            inspect(self.p, self.proof, 515, self.rows[:2], True)

    def test_different_price_or_missing_size(self):
        self.assertEqual(
            inspect(
                self.p,
                self.proof,
                515,
                [{**self.mine, "px": 30217}, self.buy, self.other],
                False,
            ),
            "direction",
        )
        self.assertEqual(
            inspect(
                self.p,
                self.proof,
                515,
                [self.mine, {**self.buy, "qty": 3300}, self.other],
                False,
            ),
            "crowded",
        )
        self.assertEqual(
            inspect(
                self.p,
                self.proof,
                515,
                [self.mine, {**self.buy, "owner": 515}, self.other],
                False,
            ),
            "depth",
        )

    def test_exhaustion_is_a_day_comparison(self):
        self.assertEqual(classify(0, {}), "no_one")
        self.assertEqual(classify(1, {}), "no_normal")
        self.assertEqual(classify(1, {"normal": 12}), "normal")
        self.assertEqual(classify(1, {k: 2 for k in STAGES}), "eligible")

    def test_competing_buyer_requires_visible_sell_capacity(self):
        # 买方不能误把本人同价的底仓单当作竞争者，也不能拿旧计划分值代替当拍评分。
        p = {**self.p, "side": "Buy"}
        proof = ("100", "Buy", "active", 1)
        rows = [
            {**self.buy, "source": "P"},
            self.mine,
            {**self.buy, "owner": 509, "order": 19},
        ]
        self.assertEqual(inspect(p, proof, 513, rows, True), "eligible")
        for score in ("outside", "insufficient", "0", "-359"):
            self.assertEqual(
                inspect(p, (score, *proof[1:]), 513, rows, False), "narrow"
            )
        self.assertEqual(inspect(p, proof, 513, rows[:2], False), "unique")
        with self.assertRaises(ValueError):
            inspect({**p, "bid": 30213, "ask": 30214}, proof, 513, rows, False)
