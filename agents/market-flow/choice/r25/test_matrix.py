import unittest
from matrix import compare


class Matrix(unittest.TestCase):
    def test_revaluation_compared_to_both_controls(self):
        data = {
            name: {7: {"two": str(n)}}
            for name, n in zip(("uniform", "pace", "decay", "both"), (10, 11, 8, 15))
        }
        r = {row["effect"]: row["median"] for row in compare(data, "two")}
        self.assertEqual(r["decay"], -2)
        self.assertEqual(r["decay_on_pace"], 4)
        self.assertEqual(r["interaction"], 6)
        del data["pace"][7]
        with self.assertRaises(ValueError):
            compare(data, "two")
