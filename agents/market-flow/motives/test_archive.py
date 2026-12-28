"""由逐日数据复核分组和合并后的表格。"""
import csv
import gzip
import io
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "research"))
from windows import combined, summary, write


class ArchiveTest(unittest.TestCase):
    def test_paired_samples(self):
        with gzip.open(HERE / "daily.csv.gz", "rt") as stream:
            rows = list(csv.DictReader(stream))
        for filename, calculate in [("comparison.csv", summary), ("combined.csv", combined)]:
            output = io.StringIO()
            result = list(calculate(rows))
            self.assertTrue(result)
            write(output, result)
            self.assertEqual(output.getvalue(), (HERE / filename).read_text())
            self.assertGreaterEqual(len({r["variant"] for r in result}), 2)
