"""复核时点、方向与 T+1 可执行量相互独立。"""

import json
import unittest

from follow import scan, summarize


def event(t, kind, **data):
    d, p = divmod(t - 1, 255)
    return f"F31,{d + 1},{p + 1}," + json.dumps({kind: data}, separators=(",", ":"))


def order(t, oid=1, side="Buy", reason="PositionRisk"):
    return event(
        t,
        "Submitted",
        order=oid,
        account="2",
        code=3,
        side=side,
        qty="200",
        motive={"Retail": {"style": "DipBuyer", "reason": reason}},
    )


def trade(t, side="Buy", buyer=1, seller=2):
    return event(
        t, "Execution", side=side, taker=buyer, maker=seller, code=3, qty="100"
    )


def decision(
    t, stock=3, owner=2, reason="PositionRisk", want=-100, eligible=-100, send=0
):
    return (
        f"R31,{t},{owner},DipBuyer,3,Reduce,PositionRisk,-100,{stock},Reduce,{reason},"
        f"{want},{eligible},100,102,2,200,105,0,0,0,{send},0,0,0,0,0,100,0.75"
    )


class Follow(unittest.TestCase):
    def test_sweep_and_lunch(self):
        c = scan(
            [
                order(130),
                trade(130),
                trade(130, seller=4),
                decision(131, stock=4),
                decision(132, owner=3),
                decision(145, send=1),
                order(145, 3, "Sell"),
                trade(150, buyer=5, seller=3),
                trade(151, buyer=6, seller=3),
            ]
        )
        for name in "bought reviewed lunch reversed lunch_reversed eligible sent submitted filled".split():
            self.assertEqual(c[name], 1, name)

    def test_first_review_only(self):
        c = scan(
            [
                order(20),
                trade(20),
                decision(21, reason="PersonalAnalysis"),
                decision(22),
            ]
        )
        self.assertEqual((c["reviewed"], c["other"], c["reversed"]), (1, 1, 0))

    def test_expiry_and_day_end(self):
        c = scan(
            [
                order(20),
                trade(20),
                decision(36),
                order(252, 5),
                trade(252, buyer=5),
                decision(271),
            ]
        )
        self.assertEqual((c["bought"], c["reviewed"]), (2, 0))
        self.assertIsNone(summarize(c)["reverse_pct"])

    def test_passive_auction_and_other_reason_excluded(self):
        c = scan(
            [
                order(5),
                trade(10, None),
                order(20, 3),
                trade(21, "Sell", 3),
                order(22, 5, reason="PersonalAnalysis"),
                trade(22, buyer=5),
                decision(23),
            ]
        )
        self.assertEqual(c["bought"], 0)

    def test_intent_without_executable_shares(self):
        c = scan([order(16), trade(16), decision(17, eligible=0)])
        self.assertEqual((c["reversed"], c["eligible"], c["submitted"]), (1, 0, 0))

    def test_holding_counts_as_review(self):
        c = scan([order(16), trade(16), decision(17, want=0, eligible=0)])
        self.assertEqual((c["reviewed"], c["other"], c["reversed"]), (1, 1, 0))

    def test_late_active_rejected(self):
        with self.assertRaises(ValueError):
            scan([order(16), trade(17)])

    def test_adding(self):
        c = scan([order(16), trade(16), decision(17, want=100, eligible=100)])
        self.assertEqual((c["reviewed"], c["added"], c["reversed"]), (1, 1, 0))

    def test_locked_target_has_different_reason(self):
        c = scan([order(16), trade(16), decision(17, reason="T1Locked", eligible=0)])
        self.assertEqual((c["reversed"], c["locked"], c["other"]), (0, 1, 1))

    def test_sell_arrival_distinct_from_decision(self):
        c = scan([order(16), trade(16), decision(17, send=1)])
        self.assertEqual((c["sent"], c["submitted"], c["filled"]), (1, 0, 0))
