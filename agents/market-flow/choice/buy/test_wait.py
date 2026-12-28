"""检查同一计划内先等后买的判据。"""
import unittest
from wait import Book


def order(oid, plan=0, owner=3, side='Buy'):
    return dict(order=oid, account=str(owner), side=side, qty='500',
                motive={'InstitutionPlan': {}} if side == 'Buy' else None,
                plan=dict(owner=str(owner), sequence=str(plan)))


class Wait(unittest.TestCase):
    def setUp(self):
        self.b = Book()
        self.b.submit(16, order(1))
        self.b.submit(16, order(2, owner=4, side='Sell'))

    def fill(self, tick, side, oid, qty=500):
        self.b.trade(dict(buyer=3, seller=4, buy_order=oid, sell_order=2,
                          qty=qty, tick=tick, phase='Continuous', side=side))

    def cancel(self, oid=1, qty=500, tick=20, reason='Voluntary'):
        self.b.cancel(tick, dict(order=oid, account='3', qty=str(qty), reason=reason))

    def test_same_plan(self):
        self.cancel()
        self.b.submit(21, order(3))
        self.fill(21, 'Buy', 3)
        r, = self.b.plans()
        self.assertEqual((r['wait'], r['active'], r['delay'], r['first_reason']), (1, 500, 5, 'Voluntary'))

    def test_separate_plan(self):
        self.b.submit(21, order(3, 7))
        self.fill(21, 'Buy', 3)
        self.cancel(tick=255, reason='DayEnd')
        old, new = self.b.plans()
        self.assertEqual((old['wait'], old['active'], new['wait'], new['active']), (1, 0, 0, 500))

    def test_partial_active(self):
        self.fill(16, 'Buy', 1, 100)
        self.cancel(qty=400)
        r, = self.b.plans()
        self.assertEqual((r['wait'], r['active'], r['first_filled']), (0, 100, 100))

    def test_passive(self):
        self.fill(26, 'Sell', 1)
        r, = self.b.plans()
        self.assertEqual((r['wait'], r['active'], r['passive']), (1, 0, 500))

    def test_same_minute(self):
        self.fill(16, 'Sell', 1)
        r, = self.b.plans()
        self.assertEqual(r['wait'], 0)

    def test_missing_terminal(self):
        with self.assertRaises(ValueError):
            list(self.b.plans())

    def test_wrong_owner(self):
        o = order(3)
        o['plan']['owner'] = '4'
        with self.assertRaises(ValueError):
            self.b.submit(21, o)
