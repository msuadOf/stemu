"""高价补充组必须与其实际对照配对，不得把旧高价混入同尺度结果。"""

import unittest

from sensitivity import arm, same, tally


class SensitivityTests(unittest.TestCase):
    def setUp(self):
        self.a = dict(
            price="200", version="main", code="600101", seed="503", two="5", days="25"
        )
        self.b = dict(self.a, version="value")

    def test_exact_reference(self):
        same([self.a], [self.b])
        for x in (
            dict(self.b, two="4"),
            dict(self.b, seed="7"),
            dict(self.b, price="original"),
        ):
            with self.assertRaises(ValueError):
                same([self.a], [x])
        with self.assertRaises(ValueError):
            same([self.a, self.a], [self.b])
        with self.assertRaises(ValueError):
            same([], [])

    def test_check_each_seed(self):
        rows = [
            self.a,
            dict(self.a, seed="7", two="2"),
            dict(self.a, seed="all", days="50", two="7"),
        ]
        self.assertEqual(arm(rows, "200", "main"), rows)
        self.assertEqual(tally(rows, "two"), {"503": 5, "7": 2})
        with self.assertRaises(ValueError):
            tally(rows[:-1] + [dict(rows[-1], two="8")], "two")
        with self.assertRaises(ValueError):
            arm(rows, "original", "main")

    def test_check_seeds_cannot_cancel_out(self):
        bad = dict(self.a, seed="7", two="10")
        trial = [dict(self.a, two="6"), dict(bad, two="9")]
        with self.assertRaises(ValueError):
            same([self.a, bad], trial)
