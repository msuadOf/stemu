"""实验统计按成交、封单和跨日方向分开计数。"""
import unittest
from compare import metrics, paired, validate


class CompareTest(unittest.TestCase):
    def test_zero_breaks_streak_and_is_not_a_limit_trade(self):
        def day(n, close, qty):
            return dict(seed=42, code="600101", date=f"2030-01-0{n}", prev=100, high=100,
                        low=close, close=close, qty=qty, float=10000, upper=110, lower=90,
                        upper_qty=0, lower_qty=0, sealed_ticks=0, reopened=0,
                        after_low=None, post_break_high=None, post_seal_upper_qty=0)
        rows = [day(1, 99, 100), day(2, 100, 0), day(3, 99, 100)]
        both = paired(rows, [rows[0], rows[1], day(3, 100, 0)])
        self.assertEqual(both, [dict(traded=1, opened=0, amplitude=1, post_amp=None)] * 2)
        result = metrics(rows)
        self.assertEqual((result["zero"], result["down_days"], result["longest_decline"]), (1, 2, 1))
        self.assertIsNone(result["post_amp"])
        self.assertIsNone(result["reopen_pct"])

    def test_incomplete_or_duplicate_sample_fails(self):
        row = dict(seed=42, code="600101", date="2030-01-02")
        for rows in ([row], [row, row]):
            with self.assertRaises(ValueError):
                validate(rows, "train")

    def test_archive_recomputes_each_group_and_nine_seed_total(self):
        import gzip
        import csv
        import io
        from pathlib import Path
        from compare import summarize
        root = Path(__file__).parent
        with gzip.open(root / "samples.csv.gz", "rt") as source:
            rows = list(summarize(csv.DictReader(source)))
        output = io.StringIO()
        writer = csv.DictWriter(output, fieldnames=rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
        self.assertEqual(output.getvalue(), (root / "comparison.csv").read_text())

    def test_paired_days_require_identical_keys(self):
        row = dict(seed=42, date='2030-01-02', code='600101', qty=0)
        with self.assertRaises(ValueError):
            paired([row], [])
        with self.assertRaises(ValueError):
            paired([row, row], [row])
