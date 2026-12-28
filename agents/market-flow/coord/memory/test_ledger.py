"""分账户先买、先卖、同主、收盘和观察时点。"""
import unittest
from ledger import analyze


def order(oid, side, owner=1, qty=100):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        order=oid, account=str(owner), side=side, qty=str(qty), motive='InstitutionIntraday')}})


def fill(buy, sell, price, buyer=1, seller=2, qty=100):
    return dict(type='trade', buy_order=buy, sell_order=sell, price_cents=price,
                buyer=buyer, seller=seller, qty=qty)


def tape(events):
    yield dict(type='start', version=1, seed=7, days=1, codes=['A'], ticks_per_minute=1)
    for tick in range(16, 256):
        fields = dict(tick=tick, date='2030-01-02', code='A', seed=7,
                      phase='Continuous' if tick <= 252 else 'ClosingAuction')
        for event in events.get(tick, []):
            yield dict(fields, **event)
        yield dict(fields, type='tick', last_cents=1000,
                   bar=dict(close=1000) if tick == 255 else None)
    yield dict(type='end', seed=7)


class Ledger(unittest.TestCase):
    def test_fifo_and_subsequent_quotes(self):
        row, = analyze(tape({75: [order(1,'Buy'), fill(1,9,1010)],
                             76: [order(2,'Buy'), fill(2,8,1020)],
                             135: [order(3,'Sell'), fill(7,3,1030,2,1)]}))
        self.assertEqual((row['first_buy'], row['next_buy'], row['next_sell']), (100,100,100))
        self.assertEqual((row['early_net'], row['early_pnl']), (100, -1501))
        self.assertEqual((row['gross'], row['open_pnl'], row['net']), (2000,-2000,100))
        self.assertEqual(row['positive_cost_minutes'], 101000 + 203000*59 + 102000*118)
        self.assertEqual(row['pnl'], -row['fees'])

    def test_sell_first_and_close(self):
        row, = analyze(tape({16: [order(1,'Sell',qty=200), fill(5,1,990,2,1)],
                             76: [order(3,'Buy')], 255: [fill(3,6,980)]}))
        self.assertEqual((row['early_net'],row['early_pnl']), (-100,-1551))
        self.assertEqual((row['gross'],row['open_pnl'],row['net']), (1000,0,0))
        self.assertEqual(row['positive_cost_minutes'], 0)

    def test_self_costs_no_stock(self):
        row, = analyze(tape({16:[order(1,'Buy'),order(2,'Sell'),fill(1,2,1000,1,1)]}))
        self.assertEqual((row['fees'],row['net'],row['gross'],row['pnl']), (1052,0,0,-1052))
        self.assertEqual(row['self_leg_qty'], 200)
        self.assertEqual(row['self_fee_delta'], 1052)

    def test_self_fee_is_the_increment_when_the_fill_occurs(self):
        row, = analyze(tape({16:[order(1,'Buy',qty=200),fill(1,2,1000)],
                             17:[fill(1,3,1000,1,1)]}))
        self.assertEqual((row['self_fee_delta'],row['fees']), (1,502))
        self.assertEqual(row['net'], 100)

    def test_separate_accounts(self):
        a,b = analyze(tape({16:[order(1,'Buy'),order(2,'Sell',2),fill(1,2,1000)]}))
        self.assertEqual((a['net'],b['net']), (100,-100))

    def test_invalid_tape(self):
        for rows in (list(tape({}))[:-1], list(tape({}))[0:1]+list(tape({}))[2:],
                     tape({16:[order(1,'Buy'),fill(1,2,999,3,2)]})):
            with self.assertRaises(ValueError):
                analyze(rows)

    def test_archived_ledger(self):
        import csv
        import gzip
        import io
        from pathlib import Path
        from ledger import summary, write
        root = Path(__file__).parent
        with gzip.open(root / 'accounts.csv.gz','rt') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len({(r['seed'],r['date'],r['code'],r['account']) for r in rows}), len(rows))
        self.assertEqual({int(r['seed']) for r in rows}, {7,13,42,89,503,607,709,*range(1001,1008)})
        for r in rows:
            self.assertEqual(int(r['pnl']), int(r['gross']) + int(r['open_pnl']) - int(r['fees']))
            self.assertLessEqual(int(r['self_fee_delta']), int(r['fees']))
        out = io.StringIO()
        write(out,summary(rows))
        self.assertEqual(out.getvalue(),(root/'summary.csv').read_text())
