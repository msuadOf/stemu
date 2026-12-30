import unittest

from scale import parse, float_for, changes, measure, collect


class ScaleTest(unittest.TestCase):
    def test_cash_and_account_ranges(self):
        header = "S38,42,16,2000,200000000,986000,small"
        tickets = [
            f"O,1,16,0,N,{m},B,100,{i}"
            for m, i in [("P", 2001), ("T", 2025), ("H", 2031), ("R", 2000)]
        ]

        def read(rows):
            return parse(rows, 42, 16, 2000, "small", 1)

        cash, orders, events = read([*tickets, header])
        self.assertEqual(cash, 986000)
        self.assertEqual(orders[1, 0]["new_R"], 1)
        self.assertFalse(events)
        for rows in [
            tickets,
            [header] * 2,
            [header.replace("2000,", "500,")],
            [header, "O,1,16,0,N,T,B,100,501"],
            [header, "O,2,16,0,N,T,B,100,2001"],
        ]:
            with self.assertRaises(ValueError):
                read(rows)

    def test_original_count_and_scaled_float(self):
        self.assertEqual(float_for("000812", "web"), 842105263)
        self.assertEqual(float_for("000812", "small"), 21052632)
        with self.assertRaises(ValueError):
            float_for("000812", "large")

    def test_drop_ignores_auctions_and_lunch(self):
        self.assertEqual(
            list(
                changes(
                    [(10, 120), (16, 100), (16, 90), (135, 90), (136, 72), (255, 50)]
                )
            ),
            [-1000, 0],
        )

    def test_fully_idle_and_missing_quote(self):
        rows = [(t, None, None, 0, 0, 0) for t in range(16, 253)]
        bar = dict(prev=500, high=500, low=500, close=500, qty=0)
        day = measure(rows, [], bar)
        r = collect([day, day])
        self.assertEqual(
            (r["minutes"], r["zero_pct"], r["no_trade"], r["frozen60"]),
            (474, 100, 2, 2),
        )
        self.assertEqual(r["day_all_p50"], 0)
        for field in ("minute_p90", "spread_p50", "drop_bp"):
            self.assertIsNone(r[field])
        with self.assertRaises(ValueError):
            measure(rows, [], dict(bar, qty=100))

    def test_bp_weighted_by_printed_minutes(self):
        rows = [(t, 99, 101, 0, 0, 0) for t in range(16, 253)]
        rows[0] = (16, 98, 101, 200, 100, 100)
        events = [
            (16, s, "R", "T", 100, 17, 2020, 16, 16, p, i, i + 10)
            for i, (s, p) in enumerate([("B", 100), ("S", 99)])
        ]
        r = collect(
            [measure(rows, events, dict(prev=100, high=100, low=99, close=99, qty=200))]
        )
        self.assertEqual(
            (r["two"], r["zero"], r["jump100"], r["drop_bp"]), (1, 236, 1, -100)
        )
        self.assertEqual(
            (r["minute_p90"], r["day_all_p50"], r["spread_p50"]), (100, 100, 200)
        )
