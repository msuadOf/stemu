"""对照同一批交易日、七个逐笔种子和盘前盘口。"""
import csv
import gzip
import io
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / 'research'))
from windows import summary, combined, write
from compare_dual import results, VERSIONS


class Archive(unittest.TestCase):
    def test_days(self):
        with gzip.open(HERE / 'daily.csv.gz', 'rt') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(set(VERSIONS), {r['variant'] for r in rows})
        for key, func in (('combined', combined), ('comparison', summary)):
            out = io.StringIO()
            write(out, list(func(rows)))
            self.assertEqual(out.getvalue(), (HERE / (key + '.csv')).read_text())

    def test_intraday(self):
        out = io.StringIO()
        data = list(results(HERE))
        self.assertEqual(len(data), 5)
        for r in data:
            self.assertEqual(r['paired_qty'], r['positive_qty'] + r['flat_qty'] + r['negative_qty'])
            self.assertLessEqual(r['paired_qty'], min(r['buy_qty'], r['sell_qty']))
            self.assertLessEqual(r['paired_accounts'], r['dual_accounts'])
            self.assertLessEqual(r['first_gap'], r['ordinary5'])
        write(out, data)
        self.assertEqual(out.getvalue(), (HERE / 'intraday.csv').read_text())

    def test_paired_legs(self):
        for version in (*VERSIONS, 'check', 'dlevel-check'):
            with (HERE / (version + '-pairs.csv')).open() as f:
                rows = list(csv.DictReader(f))
            self.assertEqual(len(rows), 35)
            if version.endswith('check'):
                self.assertEqual({int(r['seed']) for r in rows}, set(range(1001, 1008)))
            for r in rows:
                self.assertEqual(int(r['paired_fee_cents']),
                                 int(r['paired_buy_fee_cents']) + int(r['paired_sell_fee_cents']))
                self.assertEqual(int(r['spread_cents']) - int(r['paired_fee_cents']),
                                 int(r['paired_after_fee_cents']))
                self.assertEqual(int(r['self_qty']), sum(int(r['self_' + k + '_qty']) for k in
                    ['intraday_plan', 'plan_intraday', 'intraday_intraday', 'other']))
                self.assertLessEqual(int(r['four_both_filled']), int(r['four_orders']))
                if not version.startswith(('dlevel', 'dmerge')):
                    self.assertEqual(int(r['four_orders']), 0)
