"""拍末、观察时、到达交易部时各用本时点的价格。"""

import unittest
from quiet import observe, classify


class ZeroTest(unittest.TestCase):
    def test_split_before_and_after_tick(self):
        lines = [
            "C30P,16,501,Buy,Normal,child,30214,30215,0,100",
            "C30P,16,502,Buy,Normal,child,30214,30216,0,100",
            "C30P,15,503,Buy,Normal,child,30214,30215,0,100",
            "C30P,271,501,Buy,Normal,child,30214,30215,0,100",
            "C30T,16,503,30214,30215,30228,30228,30228,30228,30228,0,0,1,0,0,200,200,0",
        ]
        seen = observe(lines, {1})[1]
        self.assertEqual(
            (seen["p"], seen["child"], seen["t"], seen["neutral"]), (1, 1, 1, 1)
        )

    def test_one_order_at_arrival(self):
        r = dict(
            phase="Continuous",
            side="Buy",
            bid="301",
            ask="302",
            price="301",
            reason="DayEnd",
            remaining="100",
            qty="100",
            marketable="0",
            rejection="",
            source="P",
        )
        c = classify([r, dict(r, ask=""), dict(r, phase="CallAuction")])
        self.assertEqual((c["P"], c["arrival_one"], c["expired"]), (2, 1, 2))
        for change in [dict(marketable="1"), dict(remaining="40"), dict(price="302")]:
            with self.assertRaises(ValueError):
                classify([dict(r, **change)])

    def test_retail_review(self):
        r = dict(
            phase="Continuous",
            side="Sell",
            bid="401",
            ask="402",
            price="402",
            reason="RetailReview",
            remaining="100",
            qty="100",
            marketable="0",
            rejection="",
            source="R",
        )
        self.assertEqual(classify([r])["review"], 1)
        with self.assertRaises(ValueError):
            classify([dict(r, reason="unexpected")])

    def test_recheck_is_not_reorder(self):
        from quiet import followups

        rows = [
            "C30R,2910,94,Momentum,Reduce,LiquidityNeed,-10100,-10100,29179,29180,1,1,0.073,0.29,29186,29179,29179,27921,0",
            "C30R,2926,94,Momentum,Hold,NoSignal,0,0,29179,29180,0,0,-1,-1,0,0,0,27921,0",
            "C30P,2910,501,Buy,Normal,pause,29179,29180,0,12",
        ]
        trace = {}
        result = observe(rows, {12}, trace)
        self.assertEqual(result[12]["pause"], 1)
        self.assertEqual(result[12]["pick_cancel"], 1)
        old = dict(
            day="12",
            tick="24",
            account="94",
            source="R",
            closed_at="105",
            reason="RetailReview",
            side="Sell",
            order="12",
            qty="600",
            price="29184",
        )
        with self.assertRaises(ValueError):
            followups(12, trace, [])
        (hit,) = followups(12, trace, [old, dict(old, account="95", tick="124")])
        self.assertEqual(
            (hit["tick"], hit["next_tick"], hit["next_reason"], hit["new_tick"]),
            (105, 121, "NoSignal", ""),
        )
