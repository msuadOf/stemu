"""旧样本与留出样本分别核对成交路径。"""

from unittest import TestCase
from case import trajectory


class Case(TestCase):
    def test_consecutive_and_rebound(self):
        rows = [
            dict(code="300260", prev=100, close=98, lower=80),
            dict(code="300260", prev=98, close=96, lower=78),
            dict(code="300260", prev=96, close=97, lower=77),
        ]
        self.assertEqual(
            trajectory(rows), dict(start=100, end=97, decline=2, lower_close=0)
        )
        rows[2]["prev"] = 95
        with self.assertRaises(ValueError):
            trajectory(rows)
