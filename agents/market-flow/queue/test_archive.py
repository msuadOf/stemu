"""对账日线、连续竞价拍数、报价改善和成交数量。"""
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
        for tag in ['qlive']:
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

    def test_windows_and_seconds(self):
        seeds = {7, 13, 42, 89, 503, 607, 709}
        for name in ('baseline', 'qlive'):
            with (HERE / 'tape' / (name + '.csv')).open() as f:
                rows = list(csv.DictReader(f))
            self.assertEqual({int(r['seed']) for r in rows}, seeds)
            seen = set()
            for r in rows:
                key = tuple(r[k] for k in ('seed', 'side', 'age', 'rivals', 'prior_external'))
                self.assertNotIn(key, seen)
                seen.add(key)
                values = [int(r[k]) for k in ('external', 'cancel', 'waiting', 'self_only', 'censored')]
                self.assertGreaterEqual(min(values), 0)
                self.assertGreater(sum(values), 0)
        with (HERE / 'qlive-sec.csv').open() as f:
            *days, total = csv.DictReader(f)
        self.assertEqual(len({(r['seed'], r['code']) for r in days}), 15)
        self.assertEqual(int(total['continuous_seconds']), 15 * 237 * 60)
        for key in ('trades', 'no_trade_seconds', 'continuous_seconds', 'impact_samples', 'recovered'):
            self.assertEqual(sum(int(r[key]) for r in days), int(total[key]))
