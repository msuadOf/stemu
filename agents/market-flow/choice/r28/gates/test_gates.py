import unittest
from collections import Counter

import gates


def row(two=1, sold=10, eligible=100, gap=2, touch=0):
    return Counter(
        two=two, next_sold=sold, eligible=eligible, missing_bid=gap, touch=touch
    )


class GateTests(unittest.TestCase):
    def test_unmatched_marginals_do_not_pass(self):
        a = row()
        s = [gates.score(a, b) for b in [row(two=2), row(sold=11), row(gap=1)]]
        self.assertEqual(sum(r["joint"] for r in s), 0)
        self.assertEqual(sum(r["weak"] for r in s), 3)

    def test_exact_ratio_despite_falling_volume_and_worse_tail(self):
        n = 10**12
        a, b = row(sold=n, eligible=n * 10), row(2, n - 1, n * 10 - 11, 1, 1)
        r = gates.score(a, b)
        self.assertEqual((r["joint"], r["guarded"], r["more_sold"]), (1, 0, 0))
        with self.assertRaises(ValueError):
            gates.score(a, row(eligible=0))

    def test_reject_duplicate_missing_or_different_baseline(self):
        with self.assertRaises(ValueError):
            gates.index([{"k": 1}] * 2, ("k",), {(1,)})
        with self.assertRaises(ValueError):
            gates.index([], ("k",), {(1,)})
        with self.assertRaises(ValueError):
            gates.attach({"a": {7: row()}}, "a", {7: row(two=2)})

    def test_2001_remains_in_full_sample(self):
        self.assertIn(2001, gates.SCOPES["all"])
        self.assertEqual(set(gates.SCOPES["others"]), set(gates.SCOPES["all"]) - {2001})
        self.assertEqual(len(gates.SCOPES["others"]), 26)

    def test_buy_legs(self):
        lines = [
            "O,1,5,0,N,T,B,300,501",
            "O,1,15,0,A,T,R,100,501,50,5,5,900,1,2",
            "O,1,17,0,S,T,P,200,501,502,5,17,900,1,3",
        ]
        key = ("000812", 1)
        flow, orders = gates.legs(lines, {key: 900})
        r = flow[key]
        self.assertEqual((r["T_filled"], r["T_active"], r["T_auction"]), (300, 0, 100))
        self.assertEqual((r["T_lower_buy"], r["P_lower_sell"]), (300, 200))
        self.assertEqual(orders[key, 5], 300)
        with self.assertRaises(ValueError):
            gates.legs(lines + [lines[-1]], {key: 900})

    def test_gap_splits_acceptance_from_fill(self):
        self.assertEqual(gates.category(0, 120), "old_fill")
        self.assertEqual(gates.category(0, 0), "no_buy_no_trade")
        self.assertEqual(gates.category(100, 0), "new_no_trade")
        self.assertEqual(gates.category(100, 100), "new_fill")

    def test_no_candidate_is_not_a_budget_refusal(self):
        records = [
            "Y,271,0,501,dip,1000,8000,3000,1000,800",
            "Y,271,0,502,dip,1000,2000,9100,1000,0",
            "W28,271,0,501,dip,100,10000,11000,1000,0,800,0",
            "W28,271,0,502,dip,100,10000,10000,0,0,0,0",
        ]
        key = ("000812", 2)
        decision = gates.stages(records, True)
        self.assertEqual(gates.cause(decision[key, 16]), "budget_zero")
        self.assertEqual(gates.cause(decision[key, 17]), "no_candidate")
        self.assertEqual(
            gates.cause(gates.stages(records[:2], False)[key, 16]), "allowed"
        )
        self.assertEqual(
            gates.cause(gates.stages(records[1:2], False)[key, 16]), "learning_zero"
        )
        for bad in [
            records[:-1],
            records + records[:1],
            records[:2] + [records[2][:-1] + "100"] + records[3:],
        ]:
            with self.assertRaises(ValueError):
                gates.stages(bad, True)

    def test_confirm_stage_timing_and_owner(self):
        signals = ["Y,271,0,501,dip,1000,8000,3000,1000,800"]
        accepted = "O,2,16,0,N,T,B,800,501"
        for wrong in [
            accepted.replace(",16,", ",17,"),
            accepted.replace(",501", ",502"),
        ]:
            with self.assertRaises(ValueError):
                gates.stages(signals + [wrong], False, reconcile=True)
        gates.stages(signals + [accepted], False, reconcile=True)

    def test_double_price_overlap_and_ratio_of_sums(self):
        before = {p: {s: row() for s in gates.SEEDS} for p in gates.PRICES}
        after = {p: {s: row() for s in gates.SEEDS} for p in gates.PRICES}
        after["200"][2001] = row(2, 11, 100, 1)
        after["original"][7] = row(2, 2, 10, 1)
        for run in [before, after]:
            for prices in run.values():
                for r in prices.values():
                    r.update(T=r["eligible"], max_next=r["next_sold"])
        groups, _, joins = gates.overview({"before": before, "after": after})
        joint = {r["price"]: r for r in joins if r["scope"] == "all"}
        self.assertEqual(
            [joint[p]["joint"] for p in ("original", "200", "both")], [1, 1, 0]
        )
        self.assertEqual(joint["both"]["gross_joint"], 1)
        results = [
            r
            for r in groups
            if r["scope"] == "all"
            and r["price"] == "original"
            and r["version"] == "after"
        ]
        self.assertAlmostEqual(results[0]["sold_pct"], 100 * 262 / 2610)

    def test_preceding_book_requires_same_half_day(self):
        prev = (1000, 0, 1000)
        self.assertEqual(gates.previous_state(17, prev), "prior_floor")
        self.assertEqual(gates.previous_state(17, (1000, 0, 1001)), "prior_room")
        self.assertEqual(gates.previous_state(17, (1000, 0, 0)), "prior_no_ask")
        self.assertEqual(gates.previous_state(17, (1000, 1001, 1002)), "prior_bid")
        for t in (16, 136):
            self.assertEqual(gates.previous_state(t, prev), "prior_break")
        with self.assertRaises(ValueError):
            gates.previous_state(17, (1000, 0, 999))
