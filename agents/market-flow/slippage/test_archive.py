"""对账日线、连续竞价拍数、让价和成交数量。"""
from collections import Counter
import csv
import gzip
import io
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / 'research'))
from windows import combined, summary, write


class Archive(unittest.TestCase):
    def test_daily(self):
        with gzip.open(HERE / 'daily.csv.gz', 'rt') as f:
            rows = list(csv.DictReader(f))
        for filename, func in [('comparison.csv', summary), ('combined.csv', combined)]:
            report = list(func(rows))
            self.assertGreaterEqual(len({row['variant'] for row in report}), 2)
            out = io.StringIO()
            write(out, report)
            self.assertEqual(out.getvalue(), (HERE / filename).read_text())

    def test_orders(self):
        for tag in ['fpositive', 'scost', 'scomp', 'swait', 'spair']:
            counts = Counter()
            with (HERE / (tag+'.csv')).open() as f:
                for r in csv.DictReader(f):
                    counts[int(r['seed'])] += int(r['ticks'])
                    self.assertLessEqual(int(r['improved_filled']), int(r['improved']))
                    self.assertLessEqual(int(r['improved_filled']), int(r['filled']))
                    self.assertLessEqual(int(r['filled']), int(r['orders']))
                    self.assertLessEqual(int(r['walk_qty']), int(r['active_qty']))
                    self.assertLessEqual(int(r['walk_qty']), int(r['slip']))
                    self.assertLessEqual(int(r['one']) + int(r['wide']), int(r['both']))
            self.assertEqual(counts, {seed: 25*5*237 for seed in (7,13,42,89,503,607,709)})
