"""逐单归因、成交时点及展示边界的短夹具。"""

import json
import unittest

import gallery as g


def order(t, oid, who, side, qty, price, bid=1013, ask=1160):
    submit = dict(
        code=3,
        order=oid,
        account=str(who),
        plan=None,
        side=side,
        qty=str(qty),
        motive="InstitutionIntraday"
        if who > 500
        else {"Retail": {"style": "Panic", "reason": "PositionRisk"}},
    )
    phase = "CallAuction" if t <= 10 else "Continuous"
    return [
        f"F31,1,{t}," + json.dumps({"Submitted": submit}, separators=(",", ":")),
        f"N31,{t},{oid},{phase},Fixed({price}),{side},{qty},{bid},{ask}",
    ]


def fill(t, b, s, q, p, side="Sell", bid=1013, ask=1160):
    execution = dict(
        code=3,
        maker=s,
        taker=b,
        side=side,
        qty=str(q),
        price_cents=str(p),
        before=dict(bid_cents=str(bid), ask_cents=str(ask)),
    )
    return (
        "F31,1,"
        + str(t)
        + ","
        + json.dumps({"Execution": execution}, separators=(",", ":"))
    )


class Replay(unittest.TestCase):
    def setUp(self):
        self.legs = (
            order(44, 1, 78, "Buy", 300, 1013)
            + order(77, 2, 525, "Sell", 5300, 1013)
            + [fill(77, 1, 2, 300, 1013)]
        )
        self.call = (
            order(3, 3, 111, "Buy", 2000, 11553)
            + order(3, 4, 381, "Sell", 2500, 9491)
            + [fill(10, 3, 4, 2000, 9491, None)]
        )

    def test_partial(self):
        r = g.ledger(self.legs, 3, {})
        self.assertEqual(r["tStats"], [1, 1, 1])
        self.assertEqual(
            r["actions"][77][0][:8], [525, "S", 1013, 5300, 300, 1013, 1160, "主动"]
        )

    def test_multiple_fills(self):
        legs = (
            self.legs
            + order(79, 3, 80, "Buy", 100, 1013)
            + [fill(79, 3, 2, 100, 1013, "Buy")]
        )
        self.assertEqual(g.ledger(legs, 3, {})["actions"][77][0][4], 400)
        self.assertEqual(g.ledger(legs, 3, {})["tStats"], [1, 1, 1])

    def test_auction(self):
        r = g.ledger(self.call, 3, {})
        self.assertEqual(
            r["auction"],
            [
                [111, "R", "B", 11553, 2000, 2000, "Panic", "PositionRisk"],
                [381, "R", "S", 9491, 2500, 2000, "Panic", "PositionRisk"],
            ],
        )
        self.assertEqual(r["tStats"], [0, 0, 0])

    def test_no_open(self):
        r = g.ledger(self.call[:-1], 3, {})
        self.assertTrue(all(x[5] == 0 for x in r["auction"]))

    def test_missing_quote(self):
        with self.assertRaises(ValueError):
            g.ledger(self.call[:3] + self.call[-1:], 3, {})

    def test_fill_out_of_limit(self):
        with self.assertRaises(ValueError):
            g.ledger(self.call[:-1] + [fill(10, 3, 4, 2000, 9490, None)], 3, {})

    def test_improve(self):
        t = 31
        rows = order(t, 1, 502, "Buy", 200, 1014, 1013, 1015)
        self.assertEqual(
            g.ledger(rows, 3, {31: 15})["actions"][31][0][7:], ["内移", 15]
        )
        for bid, ask in [(0, 1015), (1014, 1015), (1013, 1014)]:
            r = g.ledger(order(t, 1, 502, "Buy", 200, 1014, bid, ask), 3, {31: 15})
            self.assertNotEqual(r["actions"][31][0][7], "内移")

    def test_silence_excludes_now_and_lunch(self):
        pts = [[t, None, 0, 1013, 1015] for t in g.TICKS]
        pts[16][2] = 300
        before = g.before(pts)
        self.assertEqual([before[t] for t in (31, 32, 136, 151)], [15, 0, 0, 15])
        pts[1][3] = None
        self.assertEqual(g.before(pts)[31], 14)

    def test_lunch_does_not_count_as_a_jump(self):
        rows = [
            fill(135, 1, 2, 300, 1167),
            fill(136, 3, 4, 300, 1013),
            "O,1,135,3,S,R,T,300,78,525,44,135,1167,1,2",
            "O,1,136,3,S,R,T,300,78,525,44,136,1013,3,4",
        ]
        self.assertEqual(g.arrivals(rows, 3), {})


class Export(unittest.TestCase):
    def test_missing_scale_level(self):
        with self.assertRaises(ValueError):
            g.scale_table([])

    def test_inconsistent_sample(self):
        with self.assertRaises(ValueError):
            g.key_for("main", dict(arm="16", seed="536622037", day="7", code="600101"))

    def test_focus_shares_different_price_arms(self):
        x = dict(seed="536622037", day="7", code="600101")
        self.assertNotEqual(
            g.key_for("confirm", dict(arm="16", **x)),
            g.key_for("confirm", dict(arm="316", **x)),
        )

    def test_missing_groups(self):
        with self.assertRaises(ValueError):
            g.checked("main", [])

    def test_financial_reference(self):
        for batch in ("main", "confirm"):
            versions = g.versions(batch)
            rows = [
                dict(arm=str(a), version=v) for v in ["base", *versions] for a in g.ARMS
            ]
            self.assertEqual(
                set(g.checked(batch, rows)), {(a, v) for v in versions for a in g.ARMS}
            )
            for bad in (
                rows[1:],
                rows[:-1],
                rows + [rows[0]],
                rows + [dict(arm="16", version="extra")],
            ):
                with self.assertRaises(ValueError):
                    g.checked(batch, bad)

    def test_playback_limit(self):
        from unittest.mock import patch

        with patch.object(g, "encode", return_value="z" * 1000000):
            with self.assertRaises(ValueError):
                g.html([])


class Decision(unittest.TestCase):
    def test_quote_is_not_a_submission(self):
        values = g.revisions(["TG38,1607,3,525,Sell,1013,1158,1167,1013,1160,500"], 3)
        self.assertEqual(values, {77: [[525, "S", 1013, 1158, 1167, 1013, 1160]]})

    def test_only_changed_quote(self):
        values = g.revisions(
            [
                "Q38,31,3,502,Buy,10000,10001,10000,10001,-200,100,17,200,1000,0",
                "Q38,31,3,503,Buy,10000,10000,10000,10001,-200,100,17,200,1000,0",
                "Q38,32,1,501,Buy,10000,10001,10000,10001,-200,100,17,200,1000,0",
            ],
            3,
        )
        self.assertEqual(
            values, {31: [[502, "B", 10000, 10001, None, 10000, 10001, -200, 17]]}
        )

    def test_auction_with_partial_remainder(self):
        rows = Replay()
        rows.setUp()
        result = g.ledger(
            rows.call
            + order(20, 5, 129, "Buy", 500, 9491)
            + [fill(20, 5, 4, 500, 9491, "Buy")],
            3,
            {},
        )
        self.assertEqual(result["auction"][1][5], 2000)


class Inventory(unittest.TestCase):
    def test_intraday_change(self):
        fills = [[] for t in g.TICKS]
        fills[g.TICKS.index(28)] = [["S", 502, "T", 177, "R", 2200, 28301]]
        fills[g.TICKS.index(33)] = [["B", 502, "P", 89, "R", 5000, 28301]]
        fills[g.TICKS.index(57)] = [
            ["S", 513, "T", 502, "T", 200, 28301],
            ["S", 515, "T", 502, "T", 2000, 28301],
        ]
        prior = [502, "S", 28302, 28301, None, 28301, 28302, 2200, 30]
        self.assertEqual(g.inventory({57: [prior]}, fills), {57: [[*prior, 0]]})

    def test_ignores_same_tick_when_deciding(self):
        fills = [[] for t in g.TICKS]
        fills[g.TICKS.index(57)] = [["S", 502, "T", 177, "R", 2200, 28301]]
        with self.assertRaises(ValueError):
            g.inventory(
                {57: [[502, "S", 28302, 28301, None, 28301, 28302, 2200, 30]]}, fills
            )


class Scale(unittest.TestCase):
    def test_many_fills_in_a_minute(self):
        rows = g.scale_slice(
            [[91, 3169, 100, 3140, 3169], [92, 2960, 300, 2960, 3169]],
            [
                [["S", 20031, "H", 18249, "R", 100, 3169]],
                [
                    ["S", 1363, "R", 86, "R", 100, 2960],
                    ["S", 1363, "R", 92, "R", 200, 2960],
                ],
            ],
        )
        self.assertEqual(
            rows[1], [2960, 300, 2960, 3169, 3169, ["S", 86, "R", 100, 2960]]
        )

    def test_gap_over_lunch_and_auction(self):
        rows = g.scale_slice(
            [
                [135, 3000, 100, 3000, 3010],
                [136, 2500, 200, 2500, 2501],
                [255, 2499, 100, None, None],
            ],
            [
                [["B", 20, "R", 512, "P", 100, 3000]],
                [["S", 20, "R", 512, "P", 200, 2500]],
                [["A", 20, "R", 512, "P", 100, 2499]],
            ],
        )
        self.assertIsNone(rows[1][4])
        self.assertIsNone(rows[2][5])

    def test_missing_point(self):
        with self.assertRaises(ValueError):
            g.before([[10, None, 0, None, None]])

    def test_opening_cross_check(self):
        with self.assertRaises(ValueError):
            g.check_opening(
                [[22, "R", "S", 1020, 100, 0, "Noise", "PositionRisk"]],
                [["A", 21, "R", 22, "R", 100, 1020]],
            )


if __name__ == "__main__":
    unittest.main()
