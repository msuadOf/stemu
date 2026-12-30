"""只计窗内连续竞价，忽略开收盘集合与跨半日边界。"""

import unittest
from windows import summarize


class Matched(unittest.TestCase):
    def test_match(self):
        rows = {16: (0, 111, 0), 17: (110, 111, 20), 18: (110, 112, 0)}
        self.assertEqual(
            summarize(rows, 16, 18), dict(missing=1, both=2, penny=1, traded=1, qty=20)
        )
        with self.assertRaises(ValueError):
            summarize(rows, 15, 17)
        with self.assertRaises(ValueError):
            summarize({16: (111, 110, 0)}, 16, 16)
