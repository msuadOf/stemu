"""验证清仓、重新申报、真实成交和观察的先后次序。"""

import unittest
from cycles import Episode, Book, checked_trend, summarize


class Check(unittest.TestCase):
    def test_opening_inventory(self):
        self.assertEqual(Book(700, 500, 800).held, 1000)
        with self.assertRaises(ValueError):
            Book(500, 800, 900)

    def test_reentry_on_an_old_order(self):
        book = Book(500, 500, 1000)
        book.apply(23, 0, 1000, None)
        book.apply(40, 500, 0, (19, "T"))
        self.assertEqual(book.rows[0], Episode(23, 40, 19, "T"))
        self.assertEqual(summarize(book.rows)["previous"], 1)

    def test_t1_even_if_position_allows(self):
        book = Book(100, 100, 0)
        book.apply(18, 100, 0, (18, "P"))
        with self.assertRaises(ValueError):
            book.apply(20, 0, 100, None)

    def test_scope_and_repeated_reentry(self):
        book = Book(0, 0, 100)
        book.apply(24, 0, 100, None)
        book.apply(280, 500, 0, (260, "P"))
        book.apply(534, 0, 500, None)
        self.assertEqual(book.rows[1], Episode(534))
        self.assertEqual(summarize(book.rows)["reentered"], 1)
        self.assertEqual(summarize(book.rows)["new_plan_order"], 1)
        self.assertEqual(summarize(book.rows)["unfilled"], 1)

    def test_roundtrip_at_same_tick_does_not_fabricate_flat(self):
        book = Book(200, 200, 100)
        book.apply(24, 200, 100, (24, "T"))
        self.assertEqual(book.rows, [])

    def test_trend_checks_actual_sign(self):
        self.assertEqual(checked_trend(2001, 505, False, 0, -500, -3000), False)
        with self.assertRaises(ValueError):
            checked_trend(2001, 505, False, 0, -500, 3000)

    def test_unchanged_short_signal(self):
        for split in (False, True):
            checked_trend(2001, 505, split, -150, None, -5000)
            checked_trend(2001, 505, split, None, None, None)

    def test_incomplete_execution(self):
        book = Book(0, 0, 100)
        book.apply(20, 0, 100, None)
        with self.assertRaises(ValueError):
            book.apply(21, 100, 0, None)

    def test_placebo_and_perturbation(self):
        from cycles import placebo

        self.assertTrue(placebo("permute", 2001))
        self.assertFalse(placebo("trend", 2001))
        self.assertTrue(placebo("trend", 2010))
        self.assertFalse(placebo("permute", 503))

    def test_fee_net_cooldown(self):
        from cycles import net_exit

        self.assertEqual(net_exit(10000, 0, 10100, 100), 0)
        self.assertEqual(net_exit(10000, 0, 10101, 100), 1)
        with self.assertRaises(ValueError):
            net_exit(10000, -1, 10101, 100)
