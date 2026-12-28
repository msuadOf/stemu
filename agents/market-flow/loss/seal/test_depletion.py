"""不能把开板前的最后一笔成交等同于整个主动卖单。"""
import unittest
from depletion import Sale


class TestSale(unittest.TestCase):
    def test_split_and_passive_remainder(self):
        sale = Sale(5, 1, 1000, 11, 930)
        for qty in (500, 200):
            sale.trade(dict(tick=11, qty=qty, seller=1, buyer=2, sell_order=5, side='Sell', price_cents=930))
        sale.trade(dict(tick=12, qty=300, seller=1, buyer=3, sell_order=5, side='Buy', price_cents=930))
        self.assertEqual((sale.fills, sale.hit, sale.rest), (2, 700, 300))

    def test_wrong_owner_and_overfill(self):
        sale = Sale(5, 1, 1000, 11, 930)
        t = dict(tick=11, qty=1001, seller=1, buyer=2, sell_order=5, side='Sell', price_cents=930)
        with self.assertRaises(ValueError):
            sale.trade(t)
        with self.assertRaises(ValueError):
            sale.trade(dict(t, seller=3, qty=100))

    def test_matched_seals(self):
        from matched import paired
        sample = list(paired([
            dict(variant='rqfull', seed='7', date='D', code='X', sealed_ticks='1',
                 upper_inst='300', reopened='0', post_seal_upper_qty='300'),
            dict(variant='lsseal', seed='7', date='D', code='X', sealed_ticks='0'),
        ]))
        self.assertEqual(sample, [])

    def test_shared_seal_and_distinct_prices(self):
        from matched import paired
        row = dict(variant='rqfull', seed='7', date='D', code='X', sealed_ticks='1',
                   upper_inst='300', reopened='1', post_seal_upper_qty='400',
                   prev='500', after_low='530', post_break_high='540')
        pair = list(paired([row, dict(row, variant='lsseal', prev='1000', after_low='1050',
                                      post_break_high='1060')]))
        self.assertEqual([r[-1] for r in pair], [2.0, 1.0])
        with self.assertRaises(ValueError):
            list(paired([row]))

    def test_terminal_accounting(self):
        sale = Sale(5, 1, 1000, 11, 930)
        sale.trade(dict(tick=11, qty=700, seller=1, sell_order=5, side='Sell', price_cents=930))
        sale.trade(dict(tick=12, qty=100, seller=1, sell_order=5, side='Buy', price_cents=930))
        with self.assertRaises(ValueError):
            sale.close(dict(account='1', qty='300', reason='DayEnd'))
        sale.close(dict(account='1', qty='200', reason='DayEnd'))
        self.assertEqual((sale.other, sale.terminated, sale.reason), (100, 200, 'DayEnd'))
