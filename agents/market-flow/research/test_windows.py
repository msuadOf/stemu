"""下跌窗口和归档边界。"""
import unittest
from windows import rebound, summarize_group


def day(n, change, qty=100, peak=0, seed=1):
    return dict(date=f"2030-01-{n:02}", code="000001", seed=seed, prev=100,
                close=100+change, high=100+peak, qty=qty)


class TestWindows(unittest.TestCase):
    def test_rolls_after_five_and_excludes_right_censoring(self):
        rows = [day(i, -1) for i in range(1, 7)] + [day(7, 1, peak=2)]
        self.assertEqual(rebound(rows[:5]), (0, 0, 0, 0))
        self.assertEqual(rebound(rows[::-1]), (2, 1, 1, 0))

    def test_no_trade_and_flat_are_not_bounces(self):
        rows = [day(i, -1) for i in range(1, 6)]
        self.assertEqual(rebound(rows+[day(6, 0, 0), day(7, 1)]), (1, 0, 0, 1))
        self.assertEqual(rebound(rows+[day(6, 0, peak=1)]), (1, 0, 1, 0))
        self.assertEqual(rebound(rows+[day(6, 1, seed=2)]), (0, 0, 0, 0))

    def test_rejects_missing_and_duplicate(self):
        for rows in ([], [day(1, -1)] * 1875):
            with self.assertRaises(ValueError):
                list(summarize_group("a", "original", rows))

    def test_archive(self):
        from windows import summary, write
        import csv
        import gzip
        import io
        from pathlib import Path

        here = Path(__file__).parent
        with gzip.open(here / "daily.csv.gz", "rt") as stream:
            rows = list(summary(csv.DictReader(stream)))
        out = io.StringIO()
        write(out, rows)
        self.assertEqual(out.getvalue(), (here / "comparison.csv").read_text())
