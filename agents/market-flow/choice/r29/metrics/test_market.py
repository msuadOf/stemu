"""分辨双向分钟、午休分段、配对股票日与跨股差异。"""

from unittest import TestCase

from market import condition, cross_cv, compare, keyed, transitions


class TestMarket(TestCase):
    def test_uniform_activity(self):
        self.assertEqual(cross_cv([8, 8, 8, 8, 8]), 0)
        self.assertAlmostEqual(cross_cv([0, 0, 0, 0, 100]), 2)

    def test_zero_average_is_not_zero_dispersion(self):
        self.assertIsNone(cross_cv([0] * 5))
        with self.assertRaises(ValueError):
            cross_cv([1, 2])

    def test_invalid(self):
        with self.assertRaises(ValueError):
            cross_cv([0, 0, 1, 2, -1])

    def test_no_trade_and_frozen_independent(self):
        # 集合竞价有成交，连续竞价仍可全程冻结。
        self.assertEqual(condition(1, 1, 237), (0, 1))
        self.assertEqual(condition(0, 0, 12), (1, 0))
        self.assertEqual(condition(0, 1, 237), (1, 1))

    def test_same_count_shift(self):
        self.assertEqual(transitions([1, 0, 1], [1, 1, 0]), (1, 1, 1))

    def test_different_calendar(self):
        with self.assertRaises(ValueError):
            transitions([0, 1], [1])
        with self.assertRaises(ValueError):
            transitions([1], [5])

    def test_paired_direction(self):
        self.assertEqual(compare([1, 2, 6], [1, 4, 3]), (1, 1, 1, 0, 0, -3, 2))
        self.assertEqual(compare([1, None], [None, 2]), (0, 0, 0, 2, None, None, None))

    def test_reject_duplicate(self):
        with self.assertRaises(ValueError):
            keyed([dict(code="1"), dict(code="1")], ["code"])

    def test_lunch_break(self):
        from market import streak

        self.assertEqual(streak(136, False, 0, 59, 59), (1, 1))

    def test_gap_with_trade(self):
        from market import streak

        self.assertEqual(streak(78, False, 100, 59, 59), (60, 0))
        self.assertEqual(streak(78, True, 0, 59, 59), (0, 0))
        self.assertEqual(streak(78, False, 0, 59, 59), (60, 60))
