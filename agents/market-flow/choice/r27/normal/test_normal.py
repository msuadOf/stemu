import unittest
from collections import Counter
from normal import classify, legs, select, summarize, signs, check


def bar(close, **kw):
    v = dict(
        prev=10000,
        high=max(10010, close),
        low=min(9990, close),
        qty=1000,
        upper_qty=0,
        lower_qty=0,
        close=close,
    )
    v.update(kw)
    return v


class Window(unittest.TestCase):
    def test_exact_boundaries(self):
        self.assertEqual(classify(bar(10051)), {"rise", "positive"})
        self.assertEqual(classify(bar(10300)), {"rise", "positive"})
        self.assertFalse(classify(bar(10301)))
        self.assertEqual(classify(bar(10050)), {"range", "positive"})
        self.assertEqual(classify(bar(9950)), {"range"})
        self.assertFalse(classify(bar(9949)))

    def test_ignore_no_volume_no_movement_and_limit(self):
        for r in [
            bar(10001, qty=0),
            bar(10001, upper_qty=3),
            bar(10001, lower_qty=1),
            bar(10000, low=10000, high=10000),
        ]:
            self.assertFalse(classify(r))
        self.assertEqual(
            classify(bar(10100, low=10100, high=10100)), {"rise", "positive"}
        )

    def test_invalid_price_or_limit_volume(self):
        for r in [
            bar(10100, prev=0),
            bar(10100, high=10000),
            bar(10100, upper_qty=2000),
        ]:
            with self.assertRaises(ValueError):
                classify(r)

    def test_prior_window_retains_later_crash(self):
        a = {("x", 1): {"rise"}, ("x", 2): set(), ("x", 3): {"rise"}}
        b = {k: set() for k in a}
        self.assertEqual(select(a, b, "previous", "rise"), [("x", 2)])
        self.assertEqual(select(a, b, "same", "rise"), [("x", 1), ("x", 3)])
        self.assertEqual(select(a, b, "common", "rise"), [])
        self.assertEqual(select(a, a, "common", "rise"), [("x", 1), ("x", 3)])

    def test_misaligned_pairs_rejected(self):
        a = {("x", 1): {"rise"}}
        with self.assertRaises(ValueError):
            select(a, {}, "same", "rise")
        with self.assertRaises(ValueError):
            select(a, a, "future", "rise")

    def test_no_sample_is_not_no_effect(self):
        self.assertEqual(
            signs(
                [
                    (Counter(), Counter()),
                    (Counter(days=2), Counter(days=2)),
                    (Counter(days=1, two=1), Counter(days=1)),
                ],
                "two",
            ),
            (1, 1, 0, 1),
        )

    def test_aggregate_preserves_zero_days(self):
        data = {
            ("x", 1): Counter(days=1, qty=100),
            ("x", 2): Counter(days=1, no_trade=1, zero=237),
        }
        s = summarize(data, list(data))
        self.assertEqual((s["days"], s["qty"], s["no_trade"]), (2, 100, 1))
        self.assertFalse(summarize(data, []))


class Orders(unittest.TestCase):
    def test_split_both_sides_and_auction(self):
        r = legs(
            [
                "O,1,16,0,N,T,B,100,512",
                "O,1,17,0,N,T,S,200,513",
                "O,1,17,0,S,T,T,60,512,513,16,17,1000,1,2",
                "O,1,23,0,B,R,T,40,1,513,23,17,1000,3,2",
                "O,1,255,0,A,T,P,30,512,514,16,254,1000,1,4",
                "O,1,16,1,N,T,B,100,512",
                "O,1,16,1,B,T,R,70,512,2,16,16,1000,1,2",
            ]
        )
        x = r["000812", 1]
        self.assertEqual((x["buy_orders"], x["buy_qty"], x["buy_filled"]), (1, 100, 90))
        self.assertEqual(
            (x["buy_passive"], x["buy_auction"], x["buy_active"]), (60, 30, 0)
        )
        self.assertEqual(
            (x["sell_filled"], x["sell_passive"], x["sell_active"]), (100, 40, 60)
        )
        self.assertEqual(r["002156", 1]["buy_active"], 70)

    def test_reject_wrong_quantity_date_and_motive(self):
        n = "O,1,16,0,N,T,B,100,512"
        o = "O,1,18,0,S,T,R,60,512,1,16,18,1000,1,2"
        for data in [
            [o],
            [n, o, o],
            [n, o.replace("O,1,", "O,2,")],
            [n, o.replace(",16,18,", ",20,18,")],
            [n.replace("512", "4")],
            [n, o.replace(",S,", ",X,")],
            [n.replace("16,0", "16,5")],
            [n.replace("100", "-1")],
        ]:
            with self.assertRaises(ValueError):
                legs(data)

    def test_reject_self_trade(self):
        with self.assertRaises(ValueError):
            legs(
                ["O,1,16,0,N,T,B,100,512", "O,1,17,0,S,T,P,100,512,512,16,17,1000,1,2"]
            )

    def test_ignore_non_t_sales(self):
        self.assertFalse(
            legs(
                [
                    "O,1,1,0,N,P,B,100,512",
                    "O,1,16,0,S,P,R,100,512,1,1,16,1000,1,2",
                    "X,1,3",
                ]
            )
        )

    def test_reject_nonmatching_ledger(self):
        x = Counter(qty=120, T_all=100)
        z = Counter(
            buy_filled=100,
            buy_qty=200,
            buy_auction=100,
            sell_qty=100,
            sell_filled=100,
            sell_passive=100,
        )
        check(x, z)
        for diff in [
            dict(buy_filled=90),
            dict(buy_qty=50),
            dict(sell_active=5),
            dict(sell_filled=200, sell_passive=200, sell_qty=200),
        ]:
            with self.assertRaises(ValueError):
                check(x, Counter({**z, **diff}))


class Panel(unittest.TestCase):
    def test_paired_outlier_retains_both_sides(self):
        from normal import extreme

        def fixture(x, y):
            return {
                ("x", 1): Counter(days=1, missing_bid=x),
                ("x", 2): Counter(days=1, missing_bid=y),
            }

        rows = extreme(
            [(7, fixture(0, 3), fixture(0, 1)), (9, fixture(0, 1), fixture(13, 5))]
        )
        self.assertEqual(
            [(s, k) for s, k, a, b in rows], [(9, ("x", 1)), (7, ("x", 2))]
        )
        self.assertEqual(
            (rows[0][2]["missing_bid"], rows[0][3]["missing_bid"]), (0, 13)
        )
        self.assertEqual(extreme([]), [])

    def test_load_paired_dates(self):
        from normal import combine

        def stub(dates):
            return (
                dates,
                {("x", 1): {"rise"}},
                {("x", 1): Counter(days=1, qty=10, two=1)},
            )

        a = stub(["2030-01-01"])
        b = stub(["2030-01-02"])
        with self.assertRaises(ValueError):
            combine(a, b, "same", "rise")
        self.assertEqual(combine(a, a, "same", "rise")[0][("x", 1)]["two"], 1)
        self.assertEqual(combine(a, a, "same", "range"), ({}, {}))


class Bounds(unittest.TestCase):
    def test_liquid_check_uses_only_prior_day_baseline(self):
        from normal import combine

        classes = {("x", i): {"range"} for i in range(1, 5)}
        rows = {
            ("x", 1): Counter(two=1, missing_bid=59),
            ("x", 2): Counter(two=0, missing_bid=1),
            ("x", 3): Counter(two=5, missing_bid=60),
            ("x", 4): Counter(two=10, missing_bid=0),
        }
        other = {k: Counter(two=0, missing_bid=237) for k in rows}
        a, b = combine(([], classes, rows), ([], classes, other), "liquid", "range")
        self.assertEqual(list(a), [("x", 2)])
        self.assertEqual(b[("x", 2)]["missing_bid"], 237)
