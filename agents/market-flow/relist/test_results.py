"""从同批日线和逐笔观察复核各候选，不能用截尾记录补足五分钟。"""
import csv
import gzip
import io
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / 'research'))
from windows import combined, summary, write
from report import collect

class Results(unittest.TestCase):
    def test_full_window(self):
        def sample(delay, n, active=0):
            return dict(delay=delay, count=n, active_orders=active, passive_only_orders=0,
                        gap_orders=0, wait_minutes=0, gap_minutes=0, censored='False')
        result = collect([sample(5, 2, 1), sample(6, 1), sample('none', 1),
                          dict(sample(1, 3), censored='True')])
        self.assertEqual(result['full'], 4)
        self.assertEqual(result['relisted'], 2)
        self.assertEqual(result['active'], 1)
        self.assertEqual(result['tail'], 3)
        with self.assertRaises(ValueError):
            collect([sample(1, 1, 2)])

    def test_archive(self):
        with gzip.open(HERE / 'daily.csv.gz', 'rt') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual({r['variant'] for r in rows}, {'fpositive','qlive','rcover','rpartial'})
        for name, func in [('comparison', summary), ('combined', combined)]:
            out = io.StringIO()
            write(out, list(func(rows)))
            self.assertEqual(out.getvalue(), (HERE / (name + '.csv')).read_text())
