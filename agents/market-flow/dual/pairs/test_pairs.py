"""验证按同时在途关系匹配的外部成交差额。"""
import unittest
from pairs import analyze


def order(oid, side='Buy', owner=1, qty=100):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        account=str(owner), side=side, order=oid, qty=str(qty), motive='InstitutionIntraday')}})


def trade(buy, sell, price, qty=100, buyer=1, seller=2):
    return dict(type='trade', buyer=buyer, seller=seller, buy_order=buy, sell_order=sell,
                price_cents=price, qty=qty)


def cancel(oid, qty=100):
    return dict(type='cancel', fact={'kind': {'Terminated': dict(account='1', order=oid, qty=str(qty))}})


def tape(events):
    yield dict(type='start', version=1, seed=7, codes=['A'], days=1, ticks_per_minute=1)
    for tick in range(16, 253):
        space = dict(seed=7, code='A', date='2030-01-02', tick=tick, phase='Continuous')
        for event in events.get(tick, []):
            yield dict(space, **event)
        yield dict(space, type='tick')
    yield dict(type='end', seed=7)


class TestPairs(unittest.TestCase):
    def test_partial_and_reversed(self):
        result = analyze(tape({16: [order(1), order(2, 'Sell')],
                               17: [trade(3, 2, 101, 60, 2, 1), cancel(2, 40)],
                               18: [trade(1, 4, 99, 30), trade(1, 5, 103, 70)]}))['A']
        self.assertEqual(result['dual_minutes'], 1)
        self.assertEqual(result['paired_qty'], 60)
        self.assertEqual(result['positive_qty'], 30)
        self.assertEqual(result['negative_qty'], 30)
        self.assertEqual(result['spread_cents'], 0)

    def test_exclude_early_fills_and_nonoverlap(self):
        result = analyze(tape({16: [order(1), trade(1, 9, 100, 50), order(2, 'Sell'),
                                    trade(8, 2, 103, 100, 2, 1), trade(1, 7, 101, 50),
                                    order(3), trade(3, 6, 99)]}))['A']
        self.assertEqual(result['paired_qty'], 50)
        self.assertEqual(result['spread_cents'], 100)
        self.assertEqual(result['dual_minutes'], 0)

    def test_multiple_and_self(self):
        result = analyze(tape({16: [order(1), order(2), order(3, 'Sell'), order(4, 'Sell'),
                                    trade(1, 3, 100, 100, 1, 1), trade(2, 8, 99),
                                    trade(9, 4, 100, 100, 2, 1)]}))['A']
        self.assertEqual(result['self_qty'], 100)
        self.assertEqual(result['paired_qty'], 100)
        self.assertEqual(result['spread_cents'], 100)
        self.assertEqual(result['overlap_orders'], 4)

    def test_bad_input(self):
        for rows in [tape({16: [order(1), cancel(1, 1)]}), list(tape({}))[:-1],
                     tape({16: [order(1), trade(1, 3, 100, 200)]})]:
            with self.assertRaises(ValueError):
                analyze(rows)
