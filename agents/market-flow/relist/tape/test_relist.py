"""检验撤单重报的身份、成交余量、时间和缺档口径。"""
import unittest
from relist import analyze


def order(oid, owner=1, seq=3, side='Buy'):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        account=str(owner), order=oid, qty='200', side=side,
        plan=dict(owner=str(owner), sequence=str(seq)), motive={'InstitutionPlan': {}})}})


def cancel(oid, qty=200, reason='Voluntary'):
    return dict(type='cancel', fact={'kind': {'Terminated': dict(
        account='1', order=oid, qty=str(qty), reason=reason)}})


def tape(events, gaps=()):
    yield dict(type='start', seed=7, days=1, version=1, codes=['A'], ticks_per_minute=1)
    for tick in range(1, 253):
        phase = 'CallAuction' if tick <= 10 else 'PreOpen' if tick <= 15 else 'Continuous'
        base = dict(seed=7, code='A', date='2030-01-02', phase=phase, tick=tick)
        for event in events.get(tick, []):
            yield dict(base, **event)
        yield dict(base, type='tick', bids=[] if tick in gaps else [[105, 100]], asks=[])
    yield dict(type='end', seed=7)


class TestRelist(unittest.TestCase):
    def test_opening_partial_and_fifth_minute(self):
        trade = dict(type='trade', buy_order=1, sell_order=2, buyer=1, seller=2, qty=100)
        rows = analyze(tape({1: [order(1)], 10: [trade], 16: [cancel(1, 100)],
                             17: [order(3, seq=4), order(4, owner=2), order(5, side='Sell')],
                             21: [order(6)]}, {16, 19, 21}))
        self.assertEqual(rows['Buy', 'CallAuction', 5, False],
                         dict(count=1, wait_minutes=5, gap_minutes=2, gap_orders=1))

    def test_same_tick_then_late_then_missing(self):
        rows = analyze(tape({16: [order(1), cancel(1), order(2), cancel(2)],
                             22: [order(3), cancel(3)]}, {21}))
        for delay, wait in ((0, 0), (6, 5), ('none', 5)):
            self.assertEqual(rows['Buy', 'Continuous', delay, False],
                             dict(count=1, wait_minutes=wait, gap_minutes=0, gap_orders=0))

    def test_tail_and_sell_side(self):
        rows = analyze(tape({247: [order(1, side='Sell'), cancel(1)],
                             248: [order(2, side='Sell'), cancel(2)],
                             252: [order(3, side='Sell')]}))
        self.assertEqual(rows['Sell', 'Continuous', 1, False]['gap_minutes'], 1)
        self.assertEqual(rows['Sell', 'Continuous', 4, True]['gap_minutes'], 4)

    def test_exclude_other_reasons_and_preopen_cancels(self):
        self.assertFalse(analyze(tape({1: [order(1), cancel(1)],
                                      16: [order(2), cancel(2, reason='Expired')]})))

    def test_invalid_tape(self):
        for rows in (list(tape({}))[0:1]+list(tape({}))[2:], list(tape({}))[:-1],
                     tape({16: [order(1), cancel(1, qty=100)]}),
                     tape({16: [order(1), order(1)]})):
            with self.assertRaises(ValueError):
                analyze(rows)

    def test_external_aggressor_and_passive_only_on_resubmission_tick(self):
        def trade(oid, side, seller=2):
            return dict(type='trade', buy_order=oid, sell_order=12, buyer=1, seller=seller,
                        qty=100, side=side)
        rows = analyze(tape({16: [order(1), cancel(1), order(2), trade(2, 'Buy'),
                                  trade(2, 'Sell'), order(3), cancel(3), order(4),
                                  trade(4, 'Sell'), trade(4, 'Buy', 1), order(5), cancel(5),
                                  order(6)], 17: [trade(6, 'Sell')]}))
        row = rows['Buy', 'Continuous', 0, False]
        self.assertEqual(row['count'], 3)
        self.assertEqual(row['active_orders'], 1)
        self.assertEqual(row['passive_only_orders'], 1)

    def test_no_link_across_dates_or_codes(self):
        first = list(tape({16: [order(1), cancel(1)]}))
        second = list(tape({16: [order(2)]}))[1:-1]
        for header, update in [({'days': 2}, {'date': '2030-01-03'}),
                               ({'codes': ['A', 'B']}, {'code': 'B'})]:
            rows = [dict(first[0], **header), *first[1:-1],
                    *(dict(r, **update) for r in second), first[-1]]
            self.assertEqual(set(analyze(rows)), {('Buy', 'Continuous', 'none', False)})
