"""验证竞价净申报、暂不接受申报时段和开盘单侧恢复的统计边界。"""
import unittest
from opening import analyze


def order(i, side):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        account='22', order=i, qty='100', side=side, motive='InstitutionIntraday')}})


def tape(events, liquidity):
    yield dict(type='start', seed=7, days=1, codes=['A'], version=1, ticks_per_minute=1)
    for tick in range(1, 253):
        phase = 'CallAuction' if tick <= 10 else 'PreOpen' if tick <= 15 else 'Continuous'
        meta = dict(seed=7, tick=tick, phase=phase, date='2030-01-01', code='A')
        for e in events.get(tick, []):
            yield dict(meta, **e)
        bids, asks = liquidity(tick)
        yield dict(meta, type='tick', bids=bids, asks=asks, upper=1100, lower=900)
    yield dict(type='end', seed=7)


BIDS = [[999, 100]]
ASKS = [[1001, 100]]


class Opening(unittest.TestCase):
    def test_sale_exhausted_and_first_sale_not_resting(self):
        events = {1: [order(1, 'Buy'), order(2, 'Sell'), order(3, 'Buy')],
                  10: [dict(type='trade', qty=100)],
                  11: [order(4, 'Sell'), dict(type='cancel', fact={'kind': {'Terminated': dict(
                      order=4, account='22', reason='Aborted', qty='100')}})],
                  16: [order(5, 'Sell')], 18: [order(6, 'Sell')]}
        buy, sell = analyze(tape(events, lambda t: (BIDS, ASKS if t >= 18 else [])))
        self.assertEqual(buy['residual'], 100)
        self.assertEqual(sell['cause'], 'matched')
        self.assertEqual(sell['pre_aborted'], 1)
        self.assertEqual(sell['pre_accounts'], 1)
        self.assertEqual(sell['repeat1'], 1)
        self.assertEqual(sell['repeat5'], 1)
        self.assertEqual(sell['repeat_day'], 1)
        self.assertEqual(buy['repeat_day'], 0)
        self.assertEqual(sell['first'], 1)
        self.assertEqual(sell['return_minute'], 3)
        self.assertEqual(sell['ordinary5'], 2)
        self.assertEqual(sell['first_kind'], 'InstitutionIntraday')

    def test_incoming_sale_consumes_bid_without_leaving_ask(self):
        events = {1: [order(1, 'Buy'), order(3, 'Buy')],
                  16: [order(5, 'Sell'), dict(type='trade', qty=100, side='Sell', buyer=1, seller=2)]}
        _, sale = analyze(tape(events, lambda t: (BIDS, [])))
        self.assertEqual(sale['first_submitted_qty'], 100)
        self.assertEqual(sale['first_matched_qty'], 100)
        self.assertEqual(sale['first_active_external_qty'], 100)

    def test_limit_and_late_censoring(self):
        buy, sell = analyze(tape({1: [order(1, 'Buy')]}, lambda t: ([[1100, 100]], [])))
        self.assertEqual(sell['cause'], 'absent')
        self.assertEqual(sell['initial'], 'limit')
        self.assertEqual(sell['ordinary5'], 0)
        self.assertIsNone(sell['first'])
        self.assertIsNone(sell['return_minute'])

    def test_missing_minute_and_invalid_residual(self):
        rows = list(tape({}, lambda t: ([], [])))
        for bad in (rows[:-1], rows[:16]+rows[17:], tape({}, lambda t: (BIDS, []))):
            with self.assertRaises(ValueError):
                analyze(bad)

class Archive(unittest.TestCase):
    def test_reconcile(self):
        from collections import Counter
        import csv
        import gzip
        from pathlib import Path
        here = Path(__file__).resolve().parent
        with gzip.open(here / 'baseline.csv.gz', 'rt') as fh:
            rows = list(csv.DictReader(fh))
        self.assertEqual(len(rows), 3500)
        self.assertEqual(len({(r['seed'], r['date'], r['code'], r['side']) for r in rows}), len(rows))
        observed, expected = Counter(), Counter()
        for r in rows:
            observed[r['seed']] += int(r['ordinary5'])
            self.assertLessEqual(int(r['repeat1']), int(r['repeat5']))
            self.assertLessEqual(int(r['repeat5']), int(r['repeat_day']))
            self.assertLessEqual(int(r['repeat_day']), int(r['pre_accounts']))
            self.assertEqual(r['pre_submitted'], r['pre_aborted'])
            if r['initial'] == 'ordinary' and r['first_gap'] == 'True':
                self.assertEqual(r['first_submitted_qty'], r['first_matched_qty'])
        for suffix in ('', '-check'):
            with (here.parents[1] / 'relist' / ('fpositive' + suffix + '-gaps.csv')).open() as fh:
                for r in csv.DictReader(fh):
                    if r['period'] in ('first', 'next4') and r['state'] == 'inside':
                        expected[r['seed']] += int(r['minutes'])
        self.assertEqual(expected, observed)
