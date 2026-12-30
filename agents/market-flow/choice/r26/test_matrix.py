import unittest
from matrix import check_base, compare


class Matrix(unittest.TestCase):
    def test_prior_arm_relabel_only(self):
        r = {"arm": "17", "two": "9"}
        check_base(r, {"arm": "16", "two": "9"}, 16)
        for wrong in [{"arm": "16", "two": "8"}, r]:
            with self.assertRaises(ValueError):
                check_base(r, wrong, 16)

    def test_missing_seed_and_missing_price(self):
        a = {1: {"x": "0"}, 2: {"x": ""}, 3: {"x": "6"}}
        b = {1: {"x": "1"}, 2: {"x": "0"}, 3: {"x": "4"}}
        self.assertEqual(compare(a, b, "x"), (1, 0, 1, 1, -0.5))
        with self.assertRaises(ValueError):
            compare(a, {1: {"x": "3"}}, "x")
