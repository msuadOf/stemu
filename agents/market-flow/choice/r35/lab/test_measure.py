"""先约定振幅样本、分位数、半日与价差边界。"""

from unittest import TestCase
from measure import amplitude, spread, gaps, percentiles, streaks


class Samples(TestCase):
    def test_amplitude(self):
        self.assertIsNone(amplitude([], 20000))
        self.assertEqual(amplitude([20010], 20000), 0)
        self.assertEqual(amplitude([20010, 20008, 20020], 20000), 6)
        for sample, prev in [([0], 20000), ([10], 0)]:
            with self.assertRaises(ValueError):
                amplitude(sample, prev)

    def test_spread(self):
        self.assertIsNone(spread(None, 20000))
        self.assertEqual(spread(19999, 20001), 1)
        with self.assertRaises(ValueError):
            spread(1, 1)

    def test_break(self):
        self.assertEqual(
            gaps([(10, 90), (16, 100), (16, 101), (135, 101), (136, 200), (255, 100)]),
            [100, 0],
        )
        with self.assertRaises(ValueError):
            gaps([(20, 90), (19, 91)])

    def test_stats(self):
        self.assertEqual(percentiles([9, 1, 2, 4]), (3, 9, 9))
        self.assertEqual(percentiles(range(1, 101)), (50.5, 90, 99))
        self.assertEqual(percentiles([]), (None, None, None))

    def test_streak(self):
        self.assertEqual(streaks([16, 17, 20, 135, 136, 137]), [2, 1, 1, 2])
        with self.assertRaises(ValueError):
            streaks([16, 16])
