"""方向持续性须按股票和种子统计，零量或平收中断连跌。"""

from unittest import TestCase
from persistence import path


class PathTests(TestCase):
    def test_decline(self):
        values = path(
            [
                (10, 9, 1),
                (9, 8, 1),
                (8, 7, 1),
                (7, 8, 1),
                (8, 7, 1),
                (7, 7, 0),
                (7, 6, 1),
            ]
        )
        self.assertEqual(values, (5, 3, 1, 1))

    def test_end_or_missing(self):
        self.assertEqual(path([(10, 9, 1), (9, 8, 1), (8, 7, 1)]), (3, 3, 0, 0))
        for bad in [[], [(10, 9, 0)], [(10, 9, 1), (10, 9, 1)]]:
            with self.assertRaises(ValueError):
                path(bad)
