"""检查记忆边界、已完成和有效成交分类。"""

from unittest import TestCase
from review import verdict, progress, count_gap


class TestReview(TestCase):
    def test_held_constraint(self):
        self.assertEqual(
            verdict(3, 178130, -6976, 1000, 3, 182430, 14600, -7468), "wait"
        )
        self.assertEqual(
            verdict(3, 178130, -6976, 1000, 3, 182430, 4300, -7468), "refilled"
        )
        self.assertEqual(
            verdict(3, 178130, -6976, 1000, 3, 182430, 14600, -7976), "worse"
        )
        self.assertEqual(
            verdict(3, 178130, -6976, 1000, 4, 182430, 14600, -6976), "later"
        )

    def test_no_backdating(self):
        with self.assertRaises(ValueError):
            verdict(3, 178130, -6976, 1000, 2, 182430, 14600, -7468)
        with self.assertRaises(ValueError):
            count_gap(22, 22)
        self.assertEqual(count_gap(255, 256), (1, False))

    def test_not_any_terminal_is_complete(self):
        progress("Cancelled", 1100, 900, 200, 900)
        progress("Completed", 1100, 1100, 0, 1100)
        for status, filled, rest, quantity in [
            ("Completed", 900, 200, 900),
            ("Active", 1100, 0, 1100),
            ("Cancelled", 900, 300, 900),
            ("Cancelled", 900, 200, 800),
        ]:
            with self.assertRaises(ValueError):
                progress(status, 1100, filled, rest, quantity)

    def test_prefix_excludes_first_changed_tick(self):
        from review import prefix

        sample = ["F31,1,255,a\n", "F31,2,1,b\n", "F31,2,2,c\n"]
        self.assertEqual(prefix(sample, 256), sample[:1])
        self.assertEqual(prefix(sample, 257), sample[:2])

    def test_next_day_reopening(self):
        from review import opening

        self.assertEqual(opening(254, 256), (True, True))
        self.assertEqual(opening(255, 271), (True, False))
        self.assertEqual(opening(254, 511), (False, False))
        self.assertEqual(opening(110, 112), (False, False))
