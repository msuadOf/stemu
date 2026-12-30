import unittest
from clock_audit import minute, validate, compare, match_q, orders


class Audit(unittest.TestCase):
    def test_distinguish_existing_minute_log(self):
        self.assertEqual(orders(["M,16,0,1500,100"])[0], {})
        with self.assertRaises(ValueError):
            orders(["M,16,0,1500,100,44"])

    def test_market_clock(self):
        self.assertEqual(
            [minute(1, n) for n in [1, 15, 16, 252, 253, 255]], [0, 0, 0, 238, 240, 240]
        )
        self.assertEqual(minute(2, 16), 240)

    def test_old_and_fresh(self):
        self.assertFalse(validate(5454, 4336, 4336, 4800, 933))
        self.assertTrue(validate(5454, 4336, 4818, 4800, 933))
        self.assertTrue(validate(5454, 4336, 4300, 240, 933))
        with self.assertRaises(ValueError):
            validate(5454, 5453, 4300, 2, 933)
        with self.assertRaises(ValueError):
            validate(5454, 4336, 4818, -1, 933)

    def test_replay_checks_order_and_multiplicity(self):
        a = ["O,1,x", "X,1", "X,2", "L,1,x"]
        compare(a, ["O,1,x", "M,1", "X,2", "X,1", "L,1,x"])
        with self.assertRaises(ValueError):
            compare(a, a + ["X,1"])
        with self.assertRaises(ValueError):
            compare(a, a[::-1])

    def test_distinguish_non_orders(self):
        self.assertEqual(match_q(8, 0, "pause"), "buy")
        self.assertEqual(match_q(8, 0, "no_signal_sealed"), "no_buy")
        self.assertEqual(match_q(10, 1, "pause"), "other")
        with self.assertRaises(ValueError):
            match_q(8, 1, "pause")


class Book(unittest.TestCase):
    def test_previous_tick_only_and_first_trade(self):
        from clock_audit import before

        rows = [
            dict(day="1", code="000812", tick=str(t), ask=a, qty=q)
            for t, a, q in [
                (15, "", "0"),
                (16, "2080", "0"),
                (17, "2078", "100"),
                (18, "2079", "0"),
            ]
        ]
        view = before(rows)
        self.assertEqual(view[17], (2080, True))
        self.assertEqual(view[18], (2078, False))
        self.assertNotIn(16, view)

    def test_ticket_from_revised_decision_may_fill_later(self):
        memo, buys, tickets, fills = orders(
            [
                "O,1,17,0,N,T,B,1100,512",
                "O,1,18,0,S,T,R,100,512,423,17,18,2079,15772,15775",
                "O,1,18,0,S,T,R,200,512,400,17,18,2076,15772,15776",
            ]
        )
        self.assertEqual(buys[512], [(18, 15772, 2077)])
        self.assertEqual((tickets[17, 512], fills[17, 512]), (1100, 300))
