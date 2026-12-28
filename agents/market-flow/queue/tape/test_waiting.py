"""机构在途单的观测时点、竞价改善、撤单和截尾。"""
import unittest
from waiting import analyze


def tape(events):
    yield dict(type='start', version=1, codes=['A'], seed=7, days=1, ticks_per_minute=1)
    for tick in range(16, 253):
        base = dict(date='2030-01-02', tick=tick, seed=7, code='A', phase='Continuous')
        for event in events.get(tick, []):
            yield dict(base, **event)
        yield dict(base, type='tick')
    yield dict(type='end', seed=7)


def order(oid, owner=1, side='Buy', plan=True):
    motive = {'InstitutionPlan': {}} if plan else 'InstitutionIntraday'
    return dict(type='order', fact={'kind': {'Submitted': dict(
        order=oid, account=str(owner), side=side, qty='200', motive=motive)}})


def quote(bid, ask):
    return dict(type='quote', fact={'kind': {'Quote': dict(bid_cents=bid, ask_cents=ask)}})


def fill(buy, sell, buyer, seller, qty=200):
    return dict(type='trade', buy_order=buy, sell_order=sell,
                buyer=buyer, seller=seller, qty=qty)


def cancel(oid, qty=200):
    return dict(type='cancel', fact={'kind': {'Terminated': dict(
        order=oid, account='1', qty=str(qty))}})


class TestWaiting(unittest.TestCase):
    def test_later_improvement_does_not_leak_into_earlier_state(self):
        rows = analyze(tape({16: [quote(100, 110), order(1), quote(100, 110)],
                             17: [order(2, 2, plan=False), quote(101, 110)],
                             20: [fill(1, 3, 1, 3, 100)], 22: [cancel(1, 100)]}))
        self.assertEqual(rows['Buy', 0, 0, False]['external'], 1)
        self.assertEqual(rows['Buy', 1, 1, False]['external'], 1)
        self.assertEqual(rows['Buy', 5, 1, True]['cancel'], 1)

    def test_same_owner_and_same_price_do_not_count(self):
        rows = analyze(tape({16: [quote(100, 110), order(1), quote(100, 110),
                                  order(2, plan=False), quote(101, 110),
                                  order(3, 2, plan=False), quote(101, 110)],
                             17: [fill(1, 4, 1, 1)]}))
        self.assertEqual(rows['Buy', 0, 0, False]['self_only'], 1)
        self.assertEqual(len(rows), 1)

    def test_sell_two_competitors_and_window_boundary(self):
        rows = analyze(tape({16: [quote(100, 110), order(1, side='Sell'), quote(100, 110),
                                  order(2, 2, 'Sell', False), quote(100, 109),
                                  order(3, 3, 'Sell', False), quote(100, 108)],
                             22: [fill(4, 1, 4, 1)]}))
        self.assertEqual(rows['Sell', 0, 2, False]['waiting'], 1)
        self.assertEqual(rows['Sell', 1, 2, False]['external'], 1)

    def test_late_start_is_censored_even_if_fill_observed(self):
        rows = analyze(tape({248: [order(1)], 249: [fill(1, 2, 1, 2)]}))
        self.assertEqual(rows['Buy', 0, 0, False]['censored'], 1)

    def test_filled_or_canceled_within_tick_never_enters(self):
        self.assertFalse(analyze(tape({16: [order(1), fill(1, 2, 1, 2), order(3), cancel(3)]})))

    def test_incomplete_or_inconsistent_input(self):
        for source in [list(tape({}))[:-1], list(tape({}))[0:1]+list(tape({}))[2:],
                       tape({16: [order(1), cancel(1, 100)]}),
                       tape({16: [order(1), fill(1, 2, 4, 2)]})]:
            with self.assertRaises(ValueError):
                analyze(source)

    def test_distinct_owners_and_no_inference_after_trade(self):
        rows = analyze(tape({16: [quote(100, 110), order(1), quote(100, 110),
                                  order(2, 2, plan=False), quote(101, 110),
                                  order(3, 2, plan=False), quote(102, 110),
                                  order(4, 3, plan=False), fill(4, 5, 3, 4), quote(103, 110)],
                             18: [cancel(1)]}))
        self.assertEqual(rows['Buy', 0, 1, False]['cancel'], 1)
        self.assertEqual(rows['Buy', 1, 1, False]['cancel'], 1)

    def test_wrong_event_tick_and_reused_identifier(self):
        rows = list(tape({16: [order(1), cancel(1), order(1)]}))
        with self.assertRaises(ValueError):
            analyze(rows)
