"""冻结只算同半日连续的无成交无买一拍，复核时保持首处分叉。"""

from unittest import TestCase
from freeze import windows, divergence


class Frozen(TestCase):
    def test_split(self):
        rows = {t: False for t in range(16, 253)}
        for t in range(75, 197):
            rows[t] = True
        self.assertEqual(windows(rows), [(75, 135), (136, 196)])
        rows[77] = False
        self.assertEqual(windows(rows), [(136, 196)])
        del rows[78]
        with self.assertRaises(ValueError):
            windows(rows)

    def test_first(self):
        self.assertEqual(divergence(["x", "a"], ["x", "b"]), (1, "a", "b"))
        with self.assertRaises(ValueError):
            divergence(["x"], ["x"])
