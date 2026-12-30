"""用边界和手算样本锁定估值单位与评分口径。"""

import unittest
from value import rhe, score


class Formula(unittest.TestCase):
    def test_half_even(self):
        self.assertEqual(
            [rhe(i, 2) for i in (1, 3, 5, -1, -3, -5)], [0, 2, 2, 0, -2, -2]
        )
        with self.assertRaises(ValueError):
            rhe(2, 0)

    def test_bounds(self):
        self.assertEqual(score(100, 60, 100), 0)
        self.assertEqual(score(100, 100, 150), 0)
        self.assertEqual(score(100, 79, 81), -10000)
        self.assertEqual(score(100, 119, 121), 10000)
        self.assertEqual(score(100, 87, 91), -5500)

    def test_invalid(self):
        for row in ((100, 12, 11), (0, 5, 6), (99, 0, 1)):
            with self.assertRaises(ValueError):
                score(*row)


class Evidence(unittest.TestCase):
    def test_cents(self):
        from value import cents

        self.assertEqual(cents("-0.09"), -9)
        self.assertEqual(cents("0003.04"), 304)
        self.assertEqual(cents("200000000000000000.01"), 20000000000000000001)
        for bad in ("3", "-0", "1.234", "1.x1", "3.  "):
            with self.assertRaises(ValueError):
                cents(bad)

    def test_earnings(self):
        from value import amounts

        p = dict(pe_multiple=10, quality_coefficient_bp=10_000)
        self.assertEqual(
            amounts("earnings_multiple", p, None, 200, 0), (1800, 2000, 2200)
        )
        self.assertEqual(
            amounts("earnings_multiple", p, None, -200, 0), "NonPositiveNetIncome"
        )
        self.assertEqual(amounts(None, p, None, 200, 0), "MethodDisabled")

    def test_cash_flow(self):
        from value import amounts, dcf

        # 不增长的永续现金流按 10% 折现，1000 分年收益对应约 10000 分总额。
        self.assertLessEqual(abs(dcf(1000, 0, 1000, 0) - 10000), 3)
        a = dict(equity_cost_bp=1000, terminal_growth_bp=0)
        lo, mid, hi = amounts("cash_flow", a, 0, 20, 1000)
        self.assertTrue(0 < lo < mid < hi)
        self.assertEqual(
            amounts("cash_flow", a, None, 20, 1000), "GrowthPriorUnavailable"
        )
        self.assertEqual(
            amounts("cash_flow", a, 0, 20, -5), "NonPositiveValuationEstimate"
        )
        with self.assertRaises(ValueError):
            dcf(100, 30, 1000, 1000)
        with self.assertRaises(ValueError):
            amounts("payout", a, 0, 20, 30)

    def test_scale_before_per_share(self):
        from value import quote

        self.assertEqual(quote((110, 130, 150), 5, False), (130, 22, 30))
        self.assertEqual(quote((110, 130, 150), 5, True), (3444, 583, 795))
        with self.assertRaises(ValueError):
            quote((10, 13, 11), 1, False)
        with self.assertRaises(ValueError):
            quote((10, 11, 13), 0, False)


class Trace(unittest.TestCase):
    def test_capture(self):
        from audit import initial

        row = "I,1,600610,4,Inst,502,20000,21192053,1371787,122976062413148"
        self.assertEqual(
            initial(row + ",1271,3428"), ((4, 502), (20_000, (1271, 3428)))
        )
        self.assertEqual(initial(row + ",,"), ((4, 502), (20_000, None)))
        self.assertEqual(initial(row + ",-1,-2"), ((4, 502), (20_000, None)))
        for suffix in (",,3", ",0,1", ",230,110", ",-2,-1"):
            with self.assertRaises(ValueError):
                initial(row + suffix)

    def test_partition(self):
        from audit import count_signal, report
        from collections import Counter

        counts = Counter()
        for value in (-10000, -1, None, 0, 1, 10000):
            count_signal(counts, value)
        self.assertEqual(
            report(counts),
            dict(
                total=6, valid=5, floor=1, negative=1, neutral=1, positive=1, ceiling=1
            ),
        )
        with self.assertRaises(ValueError):
            count_signal(counts, 10001)

    def test_duplicates(self):
        from audit import insert

        data = {}
        insert(data, "a", 3)
        with self.assertRaises(ValueError):
            insert(data, "a", 3)


class Replay(unittest.TestCase):
    def test_valuation_matches_issued_shares(self):
        from detail import event

        fact = dict(
            scope={"Standalone": 0},
            report_id=1,
            revenue="4.00",
            net_income_to_parent="42105264.00",
            operating_cf="2.00",
            investing_cf="0.00",
            financing_cf="0.00",
            net_new_borrowings="0.00",
        )
        available = dict(
            total_equity_estimate="421052640.00",
            per_share=dict(pessimistic="900", optimistic="1100"),
        )
        args = [
            501,
            0,
            42105264,
            "earnings_multiple",
            dict(pe_multiple=10, quality_coefficient_bp=10000),
            None,
            fact,
            {"Available": available},
        ]
        val = event(args, False)
        self.assertEqual(val["low"], 900)
        self.assertEqual(val["high"], 1100)
        with self.assertRaises(ValueError):
            event(args, True)
        args[2] //= 2
        with self.assertRaises(ValueError):
            event(args, False)

    def test_price_precision(self):
        from detail import event

        args = [
            501,
            3,
            178571428,
            "earnings_multiple",
            {},
            None,
            dict(
                scope={"Standalone": 3},
                report_id=1,
                revenue="0.00",
                net_income_to_parent="-1.00",
                operating_cf="-0.50",
                investing_cf="0.00",
                financing_cf="0.00",
                net_new_borrowings="0.00",
            ),
            {"Unavailable": {"reason": "NonPositiveNetIncome"}},
        ]
        self.assertEqual(event(args, False)["status"], "NonPositiveNetIncome")
        args[-1] = {"Unavailable": {"reason": "MethodDisabled"}}
        with self.assertRaises(ValueError):
            event(args, False)


class Opening(unittest.TestCase):
    def test_cash_and_forecast_inputs(self):
        from first_day import opening

        x = opening(3)
        self.assertEqual(x["code"], "600101")
        self.assertEqual(x["cash"], 5357142800)
        self.assertEqual(x["first_purchase"], 5811422760)
        self.assertLess(x["cash"], x["first_purchase"])
        y = opening(2)
        self.assertEqual(y["code"], "300260")
        self.assertGreater(y["cash"], y["first_purchase"])
        self.assertLess(y["cash"] - y["first_purchase"], y["conversion"])
        for i in (0, 1, 4):
            z = opening(i)
            self.assertGreater(
                z["cash"] - z["first_purchase"] - z["admin"], z["conversion"]
            )


class Cohort(unittest.TestCase):
    def test_cohort(self):
        from full import grouped, check_counts
        from collections import Counter

        sample = dict(
            total=8,
            valid=4,
            floor=2,
            negative=1,
            neutral=1,
            positive=0,
            ceiling=0,
            disabled=1,
            nonpositive_profit=2,
            nonpositive_value=0,
            no_growth=1,
        )
        check_counts(sample)
        with self.assertRaises(ValueError):
            check_counts({**sample, "floor": 3})
        with self.assertRaises(ValueError):
            check_counts({**sample, "disabled": 3})
        counts = Counter(sample)
        counts.update(sample)
        combined = grouped(("base", "original", "all", "DeepValue"), counts)
        self.assertEqual(
            (combined["total"], combined["floor"], combined["valid"]), (16, 4, 8)
        )
        self.assertEqual(combined["item"], "DeepValue")


class Boundary(unittest.TestCase):
    def test_discontinuous_interval(self):
        from value import margins

        # 区间略外时，中点法和最近端点法可给出不同强度。
        x = margins(251, 100, 250)
        self.assertEqual(score(251, 100, 250), -10000)
        self.assertTrue(x["upper_one_cent_floor"])
        self.assertFalse(x["past_high_20"])
        self.assertTrue(margins(420, 100, 250)["past_high_20"])
        self.assertTrue(margins(30, 100, 250)["past_low_20"])
        self.assertFalse(margins(1, 1, 4)["lower_one_cent_ceiling"])
        self.assertFalse(margins(200, 190, 220)["upper_one_cent_floor"])


class ObservedBoundary(unittest.TestCase):
    def test_nearest_endpoint(self):
        from edges import nearest

        self.assertEqual(nearest(1000, 1090, 1110), 4500)
        self.assertEqual(nearest(251, 100, 250), -200)
        self.assertEqual(nearest(233, 100, 250), 0)
        self.assertEqual(nearest(1000, 200, 300), -10000)
        with self.assertRaises(ValueError):
            nearest(25, 50, 10)

    def test_real_neighbor_same_session_and_interval(self):
        from edges import compare

        prev = (25, 251, 100, 250, -10000, -3000)
        new = (31, 250, 100, 250, 0, -1500)
        event = compare(prev, new, 2000)
        self.assertEqual(event["edge"], "upper_in")
        self.assertTrue(event["one_cent"])
        self.assertEqual(event["jump"], 10000)
        self.assertEqual(event["nearest_jump"], 200)
        self.assertTrue(event["tier_change"])
        self.assertTrue(event["saturated"])
        self.assertIsNone(compare(prev, (136, *new[1:]), 2000))
        self.assertIsNone(compare(prev, (277, *new[1:]), 2000))
        self.assertIsNone(compare(prev, (31, 250, 100, 251, 0, 10), 2000))
        self.assertIsNone(compare(None, new, 2000))
        with self.assertRaises(ValueError):
            compare(new, prev, 2000)

    def test_no_crossing_and_leap(self):
        from edges import compare

        previous = (16, 99, 100, 250, 10000, 3000)
        same = (17, 97, 100, 250, 10000, 3600)
        self.assertEqual(compare(previous, same, 2000), {})
        leap = (19, 251, 100, 250, -10000, -2500)
        self.assertEqual(compare(previous, leap, 2000)["edge"], "skip")
        inside = (18, 102, 100, 250, 0, 2950)
        hit = compare(previous, inside, 2000)
        self.assertEqual(hit["edge"], "lower_in")
        self.assertFalse(hit["one_cent"])
        self.assertFalse(hit["tier_change"])
        self.assertEqual(compare(inside, leap, 2000)["edge"], "upper_out")
        self.assertEqual(
            compare(inside, (20, *previous[1:]), 2000)["edge"], "lower_out"
        )

    def test_review_pair(self):
        from edges import review

        row = "P29,17,4,502,Growth,2000,missing,2000,10,none,-,0"
        key, observation = review(row)
        self.assertEqual(key, (17, 4, 502))
        self.assertEqual(observation, ("Growth", 2000, "missing", 2000, "none"))
        for bad in ("outside", "insufficient", "10001"):
            with self.assertRaises(ValueError):
                review(row.replace(",2000,missing", f",{bad},missing"))
        with self.assertRaises(ValueError):
            review(row.replace("missing", "invalid"))

    def test_denominators(self):
        from edges import compare, edge_counts, review_counts

        a = (20, 251, 100, 250, -10000, -4100)
        b = (21, 250, 100, 250, 0, -300)
        x = edge_counts(compare(a, b, 2000))
        self.assertEqual(x["pairs"], 1)
        self.assertEqual(x["upper_in"], 1)
        self.assertEqual(x["jump_sum"], 10000)
        self.assertEqual(x["nearest_jump_sum"], 200)
        self.assertEqual(edge_counts(None), {})
        self.assertEqual(edge_counts({}), {"pairs": 1})
        y = review_counts(
            ("Growth", 2000, "missing", 2000, "none"),
            "Growth",
            "NonPositiveValuationEstimate",
        )
        self.assertEqual(y["missing_at_buy"], 1)
        self.assertEqual(y["missing_no_plan"], 1)
        with self.assertRaises(ValueError):
            review_counts(("Growth", 2000, "missing", 2000, "none"), "Growth", "valid")


class Composite(unittest.TestCase):
    def test_original_and_alternative(self):
        from blend import combine

        weights = (7000, 3000, 0, 0, 0)
        self.assertEqual(combine((5000, -5000, 0, None, None), weights), 2000)
        self.assertEqual(combine((4500, -5000, 0, None, None), weights), 1650)
        self.assertEqual(combine((None, -5000, 1, 5, 2), weights), -5000)
        with self.assertRaises(ValueError):
            combine((None, None, 0, 0, 0), weights)
        with self.assertRaises(ValueError):
            combine((None, 10001, 1, 2, 3), weights)
        with self.assertRaises(ValueError):
            combine((3, 2, 1, 0, 0), (7000, 2999, 0, 0, 0))


class ConditionalSample(unittest.TestCase):
    def test_daily_total_includes_auctions(self):
        from detail import no_trade
        from audit import CODES

        rows = [
            dict(
                code=code,
                seed="1",
                date=f"2030-01-{day:02}",
                qty="0" if day == 2 and code == "600101" else "100",
            )
            for day in range(1, 26)
            for code in CODES
        ]
        self.assertEqual(no_trade(rows, 1), {(1, 3)})
        with self.assertRaises(ValueError):
            no_trade(rows[1:], 1)
        with self.assertRaises(ValueError):
            no_trade(rows, 2)
        rows[7]["date"] = "2030-01-01"
        with self.assertRaises(ValueError):
            no_trade(rows, 1)


class Roster(unittest.TestCase):
    def test_absent_review_is_measured_separately(self):
        from detail import participation

        roster = {i: "DeepValue" for i in range(501, 526)}
        observed = {k: v for k, v in roster.items() if k != 511}
        self.assertEqual(
            participation(roster, set(roster), observed, set(observed) - {523}),
            dict(unseen="511", no_continuous="511|523"),
        )
        with self.assertRaises(ValueError):
            participation(observed, set(roster), observed, set(observed))
        with self.assertRaises(ValueError):
            participation(roster, set(observed), observed, set(observed))
        with self.assertRaises(ValueError):
            participation(
                roster, set(roster), {**observed, 501: "Growth"}, set(observed)
            )


class MatchedFixture(unittest.TestCase):
    def test_same_account_nominal_range_rejects_old_mapping(self):
        from pathlib import Path
        from unittest.mock import patch
        from audit import pair

        old = {(4, 507): (755, (953, 2009))}
        stale = {(4, 507): (20000, (953, 2009))}
        converted = {(4, 507): (20000, (25236, 53207))}
        with patch("audit.snapshots", side_effect=[old, stale, old]):
            with self.assertRaisesRegex(ValueError, "区间不成比例"):
                pair((Path("fixture"), 2001, "matched"))
        with patch("audit.snapshots", side_effect=[old, converted, old]):
            _, _, counts = pair((Path("fixture"), 2001, "matched"))
        self.assertEqual(counts["600610", "high"]["ceiling"], 1)
        self.assertEqual(counts["600610", "high"]["paired"], 1)
        self.assertEqual(counts["600610", "original"]["ceiling"], 1)
