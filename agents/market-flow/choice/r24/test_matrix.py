"""单项、组合和同一种子的交互增量必须严格配对。"""

import unittest
from matrix import contrasts


class Matrix(unittest.TestCase):
    def test_interaction_and_missing(self):
        values = {
            k: {"7": {"x": v}, "13": {"x": ""}}
            for k, v in zip(("uniform", "impact", "pace", "sell"), ("5", "3", "7", "6"))
        }
        rows = {row["effect"]: row for row in contrasts(values, "x")}
        self.assertEqual(rows["interaction"]["median"], 1)
        self.assertEqual(rows["impact"]["less"], 1)
        self.assertEqual(rows["pace_on_impact"]["more"], 1)
        self.assertEqual(rows["both"]["missing"], 1)
        self.assertEqual(rows["both"]["median"], 1)

    def test_missing_seed_cannot_drop_silently(self):
        values = {k: {"7": {"x": "2"}} for k in ("uniform", "impact", "pace", "sell")}
        values["sell"] = {"13": {"x": "2"}}
        with self.assertRaises(ValueError):
            contrasts(values, "x")
