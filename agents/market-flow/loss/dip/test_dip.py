"""连跌观察窗口、主动买入归因和市场成交口径。"""
import unittest
from dip import Book, opportunities, classify


def order(account, oid, side='Buy', motive='InstitutionIntraday'):
    return dict(account=str(account), order=oid, side=side, qty='500', motive=motive)


def trade(side='Buy', seller=3, qty=100, tick=16):
    return dict(buy_order=1, sell_order=2, buyer=2, seller=seller, qty=qty,
                side=side, tick=tick, phase='Continuous' if tick >= 16 else 'CallAuction')


class Dip(unittest.TestCase):
    def test_overlap_zero_flat_rebound(self):
        rows = [dict(prev=100, close=99, qty=100) for _ in range(5)]
        out = list(opportunities(rows + [rows[0], dict(prev=100, close=100, qty=0)] +
                                 rows + [dict(prev=100, close=100, qty=1)] +
                                 rows + [dict(prev=100, close=101, qty=1)]))
        self.assertEqual(out, [(5,5,'not_up'), (6,6,'zero'), (12,5,'not_up'), (18,5,'up')])

    def test_continuous_side_and_partial_fills(self):
        b = Book()
        b.submit(1, order(2,1))
        b.submit(1, order(3,2,'Sell'))
        b.trade(trade(None, tick=10))
        b.trade(trade('Sell'))
        b.trade(trade())
        b.trade(trade(tick=76))
        self.assertEqual((b.qty, b.external, b.active), (400,300,200))
        detail, = b.details()
        self.assertEqual((detail['qty'], detail['first_hour'], detail['orders'], detail['buyers']),
                         (200,100,1,1))

    def test_same_owner_and_invalid_owner(self):
        b = Book()
        b.submit(1, order(2,1))
        b.submit(1, order(2,2,'Sell'))
        b.trade(trade(seller=2))
        self.assertEqual((b.qty,b.self_qty,b.external,b.active), (100,100,0,0))
        self.assertEqual(list(b.details()), [])
        with self.assertRaises(ValueError):
            b.trade(trade())

    def test_unknown_direction(self):
        b = Book()
        b.submit(1, order(2,1))
        b.submit(1, order(3,2,'Sell'))
        with self.assertRaises(ValueError):
            b.trade(trade(None))

    def test_origin(self):
        self.assertEqual(classify({'Retail': dict(style='DipBuyer', action='Add', reason='X')}),
                         ('Retail','DipBuyer','Add','X'))
        self.assertEqual(classify({'InstitutionPlan': dict(opinion=dict(source='News',signal_score_bp=-10))}),
                         ('InstitutionPlan','','News','negative'))
        self.assertEqual(classify({'Hot':dict(style='Limit')}), ('Hot','Limit','',''))
        self.assertEqual(classify(None), ('unknown','','',''))
