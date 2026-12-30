"""验证人数效应和身份效应使用同一批配对种子。"""

import unittest
from contrast import pair, contrasts, changes


class Check(unittest.TestCase):
    def test_known_rosters(self):
        self.assertEqual(changes(2001), (0, 3, 0))
        self.assertEqual(changes(2010), (2, 2, 2))
        self.assertEqual(changes(2008), (2, 0, 2))
        self.assertEqual(changes(2013), (4, 0, 4))

    def test_permutation_copies_split_if_counts_match(self):
        from roster import SEEDS

        for seed in SEEDS:
            base, split, perm = changes(seed)
            self.assertEqual(base, perm)
            self.assertEqual(pair(seed, "trend", "permute"), base == split)

    def test_identity_effect_and_population_effect(self):
        values = [
            {"two": 3, "frozen60": 5},
            {"two": 4, "frozen60": 6},
            {"two": 3, "frozen60": 4},
        ]
        row = contrasts(*values)
        self.assertEqual(row["two_permute"], 0)
        self.assertEqual(row["two_numbers"], 1)
        self.assertEqual(row["frozen60_numbers"], 2)
        self.assertEqual(row["frozen60_permute"], -1)

    def test_require_same_scope(self):
        with self.assertRaises(ValueError):
            contrasts({"two": 2}, {"two": 3}, {"bids": 2})
