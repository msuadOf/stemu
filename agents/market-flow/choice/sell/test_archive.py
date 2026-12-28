"""复核单边盘口主动卖单与前轮封涨成交量及个人余量。"""
import csv
from pathlib import Path
import unittest
from slices import summarize

HERE = Path(__file__).resolve().parent


class Archive(unittest.TestCase):
    def test_excess_and_late(self):
        records = [dict(qty='300', depth='100', arrival_book_depth='500', hit='300',
                        later='0', cancelled='0', tick='16', upper_bid='False'),
                   dict(qty='400', depth='300', arrival_book_depth='300', hit='300',
                        later='50', cancelled='50', tick='17', upper_bid='True')]
        total, excess, upper, rest = summarize(records)
        self.assertEqual((total['n'], total['now'], total['eventually']), (2, 1, 1))
        self.assertEqual((excess['n'], excess['first_tick'], excess['book_covers']), (2, 1, 1))
        self.assertEqual((upper['cancelled'], rest['cancelled']), (50, 0))
        records[1]['cancelled'] = '49'
        with self.assertRaises(ValueError):
            summarize(records)

    def test_archived(self):
        for version in ('rqfull', 'sellsize'):
            with (HERE / f'{version}.csv').open() as f:
                rows = list(csv.DictReader(f))
            keys = {(r['seed'],r['code'],r['date'],r['order']) for r in rows}
            self.assertEqual(len(keys),len(rows))
            root = HERE / version if version == 'sellsize' else HERE.parents[1] / 'loss' / 'seal' / version
            with (root / 'sales.csv').open() as f:
                sales = sum(int(r['shares']) for r in csv.DictReader(f)
                            if r['motive'] == 'InstitutionIntraday')
            self.assertEqual(sales, sum(int(r['hit']) for r in rows if r['upper_bid'] == 'True'))
            with (HERE / f'{version}-summary.csv').open() as f:
                self.assertEqual(list(csv.DictReader(f)),
                    [{k:str(v) for k,v in row.items()} for row in summarize(rows)])
