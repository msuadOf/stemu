"""原价、同尺度高价与各开关必须共享同样的财报和样本身份。"""

from unittest import TestCase

from market import compare_reports, comparison, slices


class MarketTests(TestCase):
    def test_scale_and_missing(self):
        a = {1: (755, -1120, None, 0)}
        b = {1: (20000, -29669, None, 0)}
        compare_reports(a, b)
        for wrong in (
            {},
            a,
            {1: (20000, -29669, 0, 0)},
            {1: (20000, -29669, None)},
            {1: (20000, -29669, None, 0), 2: ()},
        ):
            with self.assertRaises(ValueError):
                compare_reports(a, wrong)

    def test_seed_pairs(self):
        a = {7: 2, 13: 3, 89: 4}
        self.assertEqual(
            comparison(a, {7: 2, 13: 0, 89: 10}),
            dict(delta=3, less=1, same=1, more=1, median=0),
        )
        with self.assertRaises(ValueError):
            comparison(a, {7: 2, 13: 3})

    def test_pool(self):
        rows = {(7, "600101", 1): 1, (7, "600610", 1): 2, (13, "600101", 1): 3}
        matched = dict(slices(rows))
        self.assertEqual(matched["all", "all"], [1, 2, 3])
        self.assertEqual(matched[7, "all"], [1, 2])
        self.assertEqual(matched["all", "600101"], [1, 3])
