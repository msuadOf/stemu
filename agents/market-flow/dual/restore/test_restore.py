import unittest
from restore import Book


def quote(bid, ask):
    return dict(type='quote', fact=dict(kind=dict(Quote=dict(bid_cents=bid, ask_cents=ask))))


def trade(side='Sell', owner=2):
    return dict(type='trade', side=side, before=dict(bid_cents=99, ask_cents=101), buyer=1,
                seller=owner, sell_order=1, buy_order=2)


def order(side='Buy'):
    return dict(type='order', fact=dict(kind=dict(Submitted=dict(
        account=5, side=side, order=3, motive={'Retail': {}}))))


def run(events):
    b = Book()
    for tick in range(16, 253):
        for r in events.get(tick, []) + [dict(type='tick', upper=110, lower=90)]:
            b.event(dict(r, tick=tick))
    return b.events


class Restore(unittest.TestCase):
    def test_separate_price_and_liquidity(self):
        r, = run({16: [trade(), quote(None, 101), order(), quote(98, 101)],
                  17: [trade('Buy')], 18: [order(), quote(99, 101)], 19: [trade()]})
        self.assertEqual((r['side'], r['source'], r['account']), ('bid', 'Retail', 5))
        self.assertEqual((r['quote'], r['price'], r['external'], r['maker']), (0, 2, 1, 3))

    def test_upper_and_self(self):
        r, = run({16: [trade('Buy'), quote(110, None)], 17: [trade('Sell', 1)]})
        self.assertEqual(r['state'], 'limit')
        self.assertIsNone(r['external'])
        self.assertIsNone(r['price'])

    def test_cancel_is_not_execution(self):
        self.assertEqual(run({16: [trade(), dict(type='cancel'), quote(90, None)]}), [])

    def test_last_tick_and_lower(self):
        r, = run({252: [trade(), quote(None, 90)]})
        self.assertEqual(r['state'], 'limit')
        self.assertIsNone(r['quote'])

    def test_no_double_count(self):
        self.assertEqual(len(run({16: [trade(), quote(None, 99), quote(None, 99)]})), 1)

    def test_summary_excludes_short_windows(self):
        from report import metrics
        one = dict(tick='248', quote='0', price='1', external='1', maker='2', source='Retail')
        two = dict(one, tick='247', price='', maker='6')
        r = metrics([one, two])
        self.assertEqual((r['n'], r['full'], r['quote5'], r['maker5'], r['price5']), (2, 1, 1, 0, 0))
