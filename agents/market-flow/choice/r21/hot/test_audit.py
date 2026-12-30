"""对照逐笔同户成交与异户成交。"""

import csv
import unittest
from pathlib import Path

from audit import scan


class HotTapeTest(unittest.TestCase):
    def test_partial_fill_and_external_liquidity_on_same_order(self):
        tape = [
            "O,8,222,2,N,H,S,6100,526",
            "O,8,222,2,S,R,H,2400,48,526,210,222,1135,10,11",
            "O,8,223,2,B,H,H,3700,526,526,223,222,1135,12,11",
            "O,8,223,2,B,H,H,4600,526,528,223,222,1135,12,13",
            "O,8,224,2,S,H,H,6100,526,526,223,224,1136,12,14",
        ]
        summary = scan(tape)
        self.assertEqual(summary["own"], 9800)
        self.assertEqual(summary["own_buy"], 3700)
        self.assertEqual(summary["own_sell"], 6100)
        self.assertEqual(summary["own_count"], 2)
        self.assertEqual(summary["other_hot"], 7000)
        self.assertEqual(summary["same_tick"], 0)

    def test_count_auction_and_non_hot_self_fills(self):
        summary = scan(["O,8,10,2,A,R,R,500,45,45,9,9,1135,12,11"])
        self.assertEqual(summary["own"], 500)
        self.assertEqual(summary["own_hot"], 0)
        self.assertEqual(summary["own_sell"], 0)
        self.assertEqual(summary["same_tick"], 500)

    def test_fail_on_missing_order_leg(self):
        with self.assertRaises(ValueError):
            scan(["O,8,222,2,S,H,H,1200,48"])

    def test_real_replay_withdraws_remainder_before_new_order_and_preserves_other_owners(
        self,
    ):
        def read(name):
            with (Path(__file__).parent / "results" / name).open() as f:
                return [tuple(row[:6]) for row in csv.reader(f)]

        base = read("base.csv")
        fix = read("fix.csv")
        self.assertEqual(base[:4], fix[:4])
        self.assertEqual(
            base[5:7],
            [
                ("223", "成交腿", "526", "8589941477", "", "3700"),
                ("223", "成交腿", "526", "8589941480", "", "3700"),
            ],
        )
        self.assertEqual(
            fix[4:7],
            [
                ("223", "主动撤单", "526", "8589941477", "", "3700"),
                ("223", "主动撤单", "528", "8589941478", "", "4600"),
                ("223", "申报", "526", "8589941480", "Buy", "36700"),
            ],
        )
        old_sell = ("225", "主动撤单", "526", "8589941482", "", "6100")
        new = ("225", "申报", "526", "8589941487", "Buy", "36700")
        self.assertLess(fix.index(old_sell), fix.index(new))
        self.assertEqual(
            [(row[2], row[5]) for row in fix if row[:2] == ("225", "成交腿")],
            [("491", "700"), ("526", "700"), ("479", "100"), ("526", "100")],
        )
