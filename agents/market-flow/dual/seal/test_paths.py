"""区分拍末开板、盘中反复和涨停价主动卖出的触发账户。"""
from unittest import TestCase
from paths import Book


def order(number, side, account):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        order=number, account=str(account), side=side, motive={'Hot': {'style': 'Reversal'}})}})


def quote(price):
    return dict(type='quote', fact={'kind': {'Quote': dict(bid_cents=price, ask_cents=None)}})


def sell(seller=20):
    return dict(type='trade', side='Sell', price_cents=110, buyer=10, seller=seller,
                qty=200, buy_order=1, sell_order=2)


def cancel():
    return dict(type='cancel', fact={'kind': {'Terminated': dict(
        order=1, account='10', qty='200', reason='Voluntary')}})


def tick(no, bid, events, last=109):
    return [*events, dict(type='tick', tick=no, bids=[[bid, 200]], asks=[], upper=110, last_cents=last)]


def run(*ticks):
    b = Book()
    for seq in ticks:
        for row in seq:
            b.event(row)
    return b


class TestPaths(TestCase):
    def test_sale_and_reseal(self):
        b = run(tick(16, 110, [quote(109), order(1, 'Buy', 10), quote(110)]),
                tick(17, 109, [order(2, 'Sell', 20), sell(), quote(109)], 110),
                tick(18, 110, [order(3, 'Buy', 30), quote(110)]))
        self.assertEqual([r['action'] for r in b.changes], ['seal', 'open', 'reseal'])
        self.assertEqual([r['account'] for r in b.changes], [10, 20, 30])
        self.assertEqual(b.changes[1]['source'], 'trade')
        self.assertEqual(b.changes[1]['prior_queue'], 200)
        self.assertEqual(b.changes[0]['last'], 109)
        self.assertEqual(sum(b.sales.values()), 200)

    def test_cancel_and_initial_unknown(self):
        b = run(tick(16, 110, [quote(110)]), tick(17, 109, [cancel(), quote(109)]))
        self.assertEqual(b.changes[0]['source'], 'unknown')
        self.assertEqual(b.changes[1]['source'], 'cancel')
        self.assertEqual(b.changes[1]['account'], 10)

    def test_intraminute_recovery_does_not_add_open(self):
        b = run(tick(16, 110, [quote(110)]),
                tick(17, 110, [order(2, 'Sell', 10), sell(10), quote(109),
                               order(3, 'Buy', 30), quote(110)]))
        self.assertEqual(len(b.changes), 1)
        self.assertEqual(sum(b.sales.values()), 0)

    def test_quote_mismatch(self):
        with self.assertRaises(ValueError):
            run(tick(16, 110, [quote(109)]))
