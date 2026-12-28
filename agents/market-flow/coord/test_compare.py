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
from compare_coord import results, VERSIONS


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
        self.assertEqual(len(data), 7)
        for r in data:
            self.assertEqual(r['paired_qty'], r['positive_qty'] + r['flat_qty'] + r['negative_qty'])
            self.assertLessEqual(r['paired_qty'], min(r['buy_qty'], r['sell_qty']))
            self.assertLessEqual(r['paired_accounts'], r['dual_accounts'])
            self.assertLessEqual(r['first_gap'], r['ordinary5'])
        write(out, data)
        self.assertEqual(out.getvalue(), (HERE / 'intraday.csv').read_text())

    def test_conflict_phases(self):
        for row in results(HERE):
            self.assertGreaterEqual(row['all_self'], row['self_qty'])
            self.assertEqual(row['spread_cents'] - row['paired_fee_cents'],
                             row['paired_after_fee_cents'])
            self.assertEqual(row['all_self'], row['auction_self'] + row['continuous_self'])

    def test_ledgers(self):
        from memory import ledger
        from compare_coord import SEEDS
        for version in VERSIONS:
            with gzip.open(HERE / version / 'accounts.csv.gz', 'rt') as f:
                accounts = list(csv.DictReader(f))
            self.assertEqual({r['seed'] for r in accounts}, SEEDS)
            keys = {(r['seed'], r['date'], r['code'], r['account']) for r in accounts}
            self.assertEqual(len(keys), len(accounts))
            out = io.StringIO()
            ledger.write(out, ledger.summary(accounts))
            self.assertEqual(out.getvalue(), (HERE / version / 'summary.csv').read_text())
