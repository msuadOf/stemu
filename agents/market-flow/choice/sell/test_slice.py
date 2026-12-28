"""主动成交与余单处置必须分账。"""
import unittest
from slices import Book


class TestSlice(unittest.TestCase):
    def setUp(self):
        self.book = Book()
        self.book.tick = 16
        self.book.previous = dict(asks=[], bids=[[930, 158]], upper=930)
        self.order = dict(order=42, account='10', qty='300', side='Sell', motive='InstitutionIntraday')
        self.book.submit(self.order)
        self.book.submit(dict(order=43, account='20', qty='500', side='Buy', motive=None))

    def trade(self, qty, side='Sell'):
        self.book.fill(dict(qty=qty, side=side, price_cents=930, seller=10, buyer=20,
                            sell_order=42, buy_order=43, tick=self.book.tick,
            before=dict(bid_depth='358', bid_cents='930')))

    def test_partial(self):
        self.trade(100)
        self.trade(58)
        self.book.tick += 1
        self.trade(100, 'Buy')
        self.book.event(dict(tick=17, phase='Continuous', type='cancel', fact=dict(kind=dict(
            Terminated=dict(order=42, account='10', qty='42', reason='DayEnd')))))
        row, = self.book.records(7, '2030-01-02', '000812')
        self.assertEqual((row['hit'], row['later'], row['cancelled']), (158, 100, 42))
        self.assertEqual((row['depth'], row['upper_bid']), (158, True))
        self.assertEqual((row['arrival_bid'], row['arrival_book_depth']), (930, 358))

    def test_no_active_execution(self):
        self.trade(300, 'Buy')
        self.assertFalse(list(self.book.records(7, '2030-01-02', '000812')))

    def test_unsettled(self):
        self.trade(158)
        with self.assertRaises(ValueError):
            list(self.book.records(7, '2030-01-02', '000812'))

    def test_competing_ask_excluded(self):
        self.book.previous['asks'] = [[931, 100]]
        self.book.submit(dict(self.order, order=44))
        self.assertNotIn(44, self.book.sales)
