"""只用当日同户同股的真实申报与实成归因撤单前后顺序。"""

import unittest
from follow import follow


class FollowTest(unittest.TestCase):
    def test_dont_pair_with_yesterday_or_other_investor(self):
        orders = {(20, 3, 4): "S", (278, 3, 9): "B", (279, 0, 4): "B"}
        with self.assertRaises(ValueError):
            follow(277, 3, 4, orders, {}, [])

    def test_do_not_count_late_fill_of_yesterdays_order(self):
        orders = {(16, 3, 4): "B", (21, 3, 4): "B", (274, 3, 4): "B"}
        self.assertEqual(
            follow(20, 3, 4, orders, {(16, 3, 4): 200, (274, 3, 4): 200}, [21, 26]),
            ("B", 16, 21, 21, 0),
        )

    def test_same_stock_conflict_and_buy(self):
        orders = {(16, 3, 4): "B", (18, 3, 4): "S", (21, 3, 4): "B"}
        self.assertEqual(
            follow(20, 3, 4, orders, {(21, 3, 4): 200}, [21]), ("S", 18, 21, 21, 200)
        )

    def test_no_reentry_until_next_day(self):
        orders = {(16, 3, 4): "S", (272, 3, 4): "B"}
        self.assertEqual(
            follow(20, 3, 4, orders, {}, [16, 272]), ("S", 16, None, None, 0)
        )

    def test_reject_sale_to_long_mismatch(self):
        from follow import verify_side

        verify_side("S", -1100)
        verify_side("B", 100)
        with self.assertRaises(ValueError):
            verify_side("S", 100)
        with self.assertRaises(ValueError):
            verify_side("B", 0)
