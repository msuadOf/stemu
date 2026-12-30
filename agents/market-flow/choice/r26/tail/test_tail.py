import unittest
from collections import Counter
from tail import (
    exit_bounds,
    overnight_ceiling,
    book,
    thin,
    combine,
    difference,
    link,
    totals,
    long_window,
)


def day(gaps=(), prints=()):
    return [
        (
            t,
            100 if t not in gaps else None,
            101,
            200 if t in prints else 0,
            100 if t in prints else 0,
            100 if t in prints else 0,
        )
        for t in range(16, 253)
    ]


class Tail(unittest.TestCase):
    def test_empty_bid_and_trade_are_different(self):
        x = book(day(range(16, 76), [45]))
        self.assertEqual(
            (x["missing_bid"], x["ask_only"], x["both_missing"]), (60, 60, 0)
        )
        self.assertEqual(
            (x["two"], x["zero"], x["bid60"], x["frozen60"]), (1, 236, 1, 0)
        )
        self.assertEqual(book(day(range(16, 76)))["frozen60"], 1)

    def test_gap_recovers_before_fifteen_and_does_not_double_count(self):
        x = book(day([16, 18, 32, 33], [16, 30]))
        self.assertEqual((x["starts15"], x["rebid15"], x["traded15"]), (2, 2, 1))
        self.assertEqual(x["stalled15"], 0)

    def test_gap_excludes_short_horizon_and_empty_start(self):
        rows = day([16, 121, 237, 238, 239], [121])
        rows[0] = (16, None, None, 0, 0, 0)
        x = book(rows)
        self.assertEqual((x["starts15"], x["traded15"]), (1, 0))
        self.assertEqual(x["rebid15"], 1)

    def test_gap_uses_the_next_fifteen_minutes_within_a_half(self):
        x = book(day([*range(120, 152), *range(237, 253)], [135]))
        self.assertEqual((x["starts15"], x["rebid15"], x["traded15"]), (3, 0, 1))
        self.assertEqual(x["stalled15"], 2)

    def test_lunch_resets_consecutive_gap(self):
        x = book(day(range(95, 155)))
        self.assertEqual(x["missing_bid"], 60)
        self.assertEqual((x["bid60"], x["frozen60"]), (0, 0))

    def test_empty_book_is_counted_once(self):
        xs = day()
        xs[1] = (17, None, None, 0, 0, 0)
        x = book(xs)
        self.assertEqual(
            (x["missing_bid"], x["ask_only"], x["both_missing"]), (1, 0, 1)
        )

    def test_missing_or_crossed_quote_rejected(self):
        with self.assertRaises(ValueError):
            book(day()[1:])
        xs = day()
        xs[4] = (20, 100, 100, 0, 0, 0)
        with self.assertRaises(ValueError):
            book(xs)

    def test_stress_uses_yesterday_without_crossing_symbols(self):
        data = {
            ("a", 1): Counter(bid60=1),
            ("a", 2): Counter(bid60=0),
            ("b", 1): Counter(bid60=0),
            ("b", 2): Counter(bid60=1),
        }
        self.assertEqual(thin(data), {("a", 2)})

    def test_common_prior_gap_and_repeated_days(self):
        a = {
            ("a", 1): Counter(days=1, missing_bid=9),
            ("a", 2): Counter(days=1, missing_bid=70, bid60=1),
            ("a", 3): Counter(days=1, missing_bid=5),
        }
        b = {
            ("a", 1): Counter(days=1, missing_bid=10),
            ("a", 2): Counter(days=1),
            ("a", 3): Counter(days=1, missing_bid=5),
        }
        self.assertEqual(combine(a, b, "gap")[0]["days"], 1)
        self.assertEqual(combine(a, b, "gap")[1]["missing_bid"], 0)
        self.assertEqual(combine(a, b, "thin")[0]["days"], 0)

    def test_comparison_preserves_negative_net_and_zeros(self):
        a = {
            ("x", 1): Counter(days=1, next_net=-20, bid60=1),
            ("x", 2): Counter(days=1, events=1, qty=10),
        }
        b = {
            ("x", 1): Counter(days=1, bid60=1),
            ("x", 2): Counter(days=1, events=1, qty=20),
        }
        self.assertEqual(combine(a, b, "all")[0]["next_net"], -20)
        self.assertEqual(combine(a, b, "thin")[1]["qty"], 20)
        self.assertEqual(combine(a, b, "thin")[0]["next_net"], 0)
        b["x", 1]["bid60"] = 0
        self.assertEqual(combine(a, b, "thin")[1]["days"], 0)
        with self.assertRaises(ValueError):
            combine(a, {}, "all")

    def test_reduction_and_increase_are_paired(self):
        a = {
            (1, 1): Counter(two=11, bid60=1, touch=0, days=1),
            (1, 2): Counter(two=8, bid60=0, touch=1, days=1),
        }
        b = {
            (1, 1): Counter(two=8, bid60=0, touch=1, days=1),
            (1, 2): Counter(two=11, bid60=1, touch=0, days=1),
        }
        x = difference(a, b)
        self.assertEqual(
            (x["new_touch"], x["lost_touch"], x["new_bid60"], x["lost_bid60"]),
            (1, 1, 1, 1),
        )

    def test_match_only_eligible_cohort_and_last_day(self):
        rows = {
            ("x", 1): Counter(two=2, days=1, T_all=100),
            ("x", 2): Counter(two=0, days=1),
        }
        cohorts = {("x", "2026-01-01"): Counter(T=100, events=1)}
        link(rows, cohorts, ["2026-01-01", "2026-01-02"])
        self.assertEqual(rows["x", 1]["T"], 100)
        self.assertEqual(rows["x", 2]["events"], 0)
        with self.assertRaises(ValueError):
            link(rows, {}, ["2026-01-01", "2026-01-02"])

    def test_daily_and_cohort_no_trade_is_one_stock_day(self):
        rows = {("x", 1): Counter(no_trade=1, days=1)}
        link(rows, {("x", "A"): Counter(no_trade=1, events=1)}, ["A", "B"])
        self.assertEqual(totals(rows["x", 1])["no_trade"], 1)
        with self.assertRaises(ValueError):
            link(rows, {("x", "A"): Counter(no_trade=0, events=1)}, ["A", "B"])

    def test_denominators_and_next_exit(self):
        x = totals(
            Counter(
                eligible=200,
                next_sold=100,
                max_next=150,
                next_cost=1000,
                next_net=990,
                open_cost=1000,
                mark=960,
                T=200,
                T_all=300,
                days=25,
                events=24,
            )
        )
        self.assertEqual(x["sold_pct"], 50)
        self.assertEqual(x["total_bp"], -250)
        self.assertEqual(x["T_all"], 300)
        self.assertIsNone(totals(Counter())["sold_pct"])

    def test_personal_exit_bounds_exclude_same_day_sales_and_spare_base(self):
        rows = [Counter(holding=100) for _ in range(40)]
        rows[25] = Counter(eligible=50, holding=120, day_sell=30)
        rows[26] = Counter(eligible=200, holding=240, day_sell=80)
        rows[27] = Counter(holding=230, day_sell=10)
        x = exit_bounds(rows)
        self.assertEqual((x["min_exit"], x["max_exit"]), (20, 60))
        self.assertEqual((x["min_next"], x["max_next"]), (10, 60))

    def test_exit_bounds_include_last_sale_once(self):
        rows = [Counter(holding=0) for _ in range(40)]
        rows[37] = Counter(eligible=200, holding=200)
        rows[38] = Counter(eligible=100, holding=300)
        rows[39] = Counter(holding=400, day_sell=300)
        x = exit_bounds(rows)
        self.assertEqual((x["min_exit"], x["max_exit"]), (300, 300))
        self.assertEqual((x["min_next"], x["max_next"]), (100, 100))

    def test_overnight_ceiling_never_pairs_different_owners(self):
        from collections import defaultdict

        records = defaultdict(Counter)
        records[1, 501, 0]["buy"] = 300
        records[2, 501, 0]["sell"] = 100
        records[2, 502, 0]["sell"] = 100
        records[2, 501, 1]["sell"] = 300
        self.assertEqual(overnight_ceiling(records, 1, 0), 100)

    def test_long_window_ignores_day_40_new_buys(self):
        rows = [Counter(holding=10) for _ in range(40)]
        rows[25].update(
            eligible=200,
            T=200,
            next_sold=10,
            end_qty=100,
            end_cost=900,
            sold_basis=1000,
            net_final=900,
            day_sell=200,
        )
        rows[39].update(eligible=300, T=300, day_sell=70, holding=500)
        x = long_window(rows, [10] * 40)
        self.assertEqual(
            (x["eligible"], x["holding40"], x["all_sales"], x["end_pnl"]),
            (200, 510, 270, 100),
        )
        self.assertEqual(x["lifetime_pnl"], 0)


if __name__ == "__main__":
    unittest.main()
