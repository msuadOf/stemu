"""综合评分忽略缺失项，跨正负数按最近偶数舍入。"""

import unittest
from detail import blend


class DetailTests(unittest.TestCase):
    def test_weighted(self):
        self.assertEqual(blend([1, None, 3, 5, 7], [2000] * 5), 4)
        self.assertEqual(blend([1, -1, 3, 0, 2], [5000, 5000, 0, 0, 0]), 0)

    def test_half_even(self):
        for a, b in [(1, 0), (3, 2), (-1, 0), (-3, -2)]:
            self.assertEqual(blend([a, 0, 0, 0, 0], [5000, 5000, 0, 0, 0]), b)

    def test_missing_votes(self):
        self.assertEqual(blend([0, None, None, None, None], [5000, 5000, 0, 0, 0]), 0)
        self.assertIsNone(blend([None, None, 5000, None, 0], [5000, 5000, 0, 0, 0]))

    def test_trend(self):
        from detail import trend

        self.assertEqual(trend(-300, -1000), -10000)
        self.assertEqual(trend(-300, 1000), 2000)
        self.assertEqual(trend(150, None), 5000)

    def test_imbalance(self):
        from detail import volume

        self.assertEqual(volume(0, 1, -1), -5000)
        self.assertEqual(volume(-100, 0, -1), 0)
        self.assertEqual(volume(-100, 2, -1), -10000)

    def test_invalid_weight_even_when_signal_missing(self):
        with self.assertRaises(ValueError):
            blend([None, 0], [-1, 10001])

    def test_malformed_path_record(self):
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from detail import log_rows

        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "2001.log"
            path.write_text(
                "P29,16,1,501,DeepValue,2000,ready,2000,0,none,-,0\n"
                + "G29,16,1,501,0,0,1,-1,extra\n"
                + "D29,16,1,501,"
                + "2000," * 15
                + "1000\n"
            )
            with self.assertRaises(ValueError):
                log_rows(path)
