"""合并各分支时只保留一次相同的主线。"""

import unittest
from archive import combine


class Archive(unittest.TestCase):
    def test_once(self):
        groups = {
            "value": [{"version": "main", "n": "2"}, {"version": "value", "n": "4"}],
            "trend": [{"version": "main", "n": "2"}, {"version": "trend", "n": "6"}],
        }
        combined = combine(groups)
        self.assertEqual([x["n"] for x in combined], ["2", "4", "6"])

    def test_unequal(self):
        for groups in (
            {
                "value": [{"version": "main", "n": "2"}],
                "trend": [{"version": "main", "n": "3"}],
            },
            {"value": [{"version": "main", "n": "2"}, {"version": "trend", "n": "3"}]},
            {"value": [{"version": "value", "n": "2"}]},
        ):
            with self.subTest(groups=groups), self.assertRaises(ValueError):
                combine(groups)
