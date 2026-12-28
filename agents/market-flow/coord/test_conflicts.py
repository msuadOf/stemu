"""按委托双方识别自成交，不从相同账户推断操作意图。"""
import unittest
from conflicts import Book


def order(oid, side, owner=1, motive='InstitutionIntraday'):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        account=str(owner), side=side, order=oid, motive=motive)}})


def trade(buyer=1, seller=1, phase='Continuous'):
    return dict(type='trade', buyer=buyer, seller=seller, buy_order=1,
                sell_order=2, phase=phase, qty=100)


class BookTest(unittest.TestCase):
    def test_separate_phases_and_intent(self):
        book = Book()
        book.record(order(1, 'Buy', motive={'InstitutionPlan': {}}))
        book.record(order(2, 'Sell'))
        book.record(trade())
        book.record(trade(phase='ClosingAuction'))
        self.assertEqual(book.counts['Continuous', 'plan_t'], 100)
        self.assertEqual(book.counts['ClosingAuction', 'plan_t'], 100)
        self.assertEqual(sum(book.counts.values()), 200)

    def test_retail_and_external(self):
        book = Book()
        book.record(order(1, 'Buy', motive={'Retail': {}}))
        book.record(order(2, 'Sell', motive={'Retail': {}}))
        book.record(trade())
        self.assertEqual(book.counts['Continuous', 'other'], 100)
        book.record(trade(seller=2))
        self.assertEqual(sum(book.counts.values()), 100)

    def test_wrong_order_owner(self):
        book = Book()
        book.record(order(1, 'Buy', owner=2))
        book.record(order(2, 'Sell'))
        with self.assertRaises(ValueError):
            book.record(trade())
