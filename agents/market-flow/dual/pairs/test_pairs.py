"""验证按同时在途关系匹配的外部成交差额。"""
import unittest
from pairs import analyze


def order(oid, side='Buy', owner=1, qty=100):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        account=str(owner), side=side, order=oid, qty=str(qty), motive='InstitutionIntraday')}})


def trade(buy, sell, price, qty=100, buyer=1, seller=2):
    return dict(type='trade', side='Buy', buyer=buyer, seller=seller, buy_order=buy, sell_order=sell,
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
    for tick in range(253, 256):
        yield dict(type='tick', seed=7, code='A', date='2030-01-02', tick=tick, phase='ClosingAuction')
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

    def test_self_motives(self):
        def other(oid, kind):
            row = order(oid, 'Sell')
            row['fact']['kind']['Submitted']['motive'] = kind
            return row
        plan = {'InstitutionPlan': {}}
        rows = [order(1), other(2, plan), trade(1, 2, 101, 100, 1, 1),
                order(3), other(4, plan), dict(trade(3, 4, 101, 100, 1, 1), side='Sell'),
                order(5), other(6, 'Other'), trade(5, 6, 101, 100, 1, 1),
                order(7), order(8, 'Sell'), trade(7, 8, 101, 100, 1, 1)]
        result = analyze(tape({16: rows}))['A']
        for role in ('intraday_plan', 'plan_intraday', 'intraday_intraday', 'other'):
            self.assertEqual(result['self_' + role + '_qty'], 100)
        self.assertEqual(result['self_qty'], 400)
        self.assertEqual(result['paired_fee_cents'], 0)

    def test_order_fee_allocation_through_close(self):
        # 买单累计 100000 分，配对 50000 分。卖单全配 51000 分，印花税 25.5 分取 26。
        rows = list(tape({16: [order(1, qty=200), order(2, 'Sell'), trade(1, 3, 500),
                              trade(4, 2, 510, 100, 2, 1)]}))
        rows.insert(-2, dict(trade(1, 5, 500), tick=255, phase='ClosingAuction', seed=7,
                             date='2030-01-02', code='A', side=None))
        result = analyze(rows)['A']
        self.assertEqual(result['paired_buy_fee_cents'], 250)
        self.assertEqual(result['paired_sell_fee_cents'], 527)
        self.assertEqual(result['paired_fee_cents'], 777)
        self.assertEqual(result['paired_after_fee_cents'], 223)
        self.assertEqual(result['buy_qty'], 100)

    def test_cumulative_fees_and_cap(self):
        from pairs import Fees
        ledger = Fees('Sell')
        ledger.execute(100)
        self.assertEqual(ledger.paid, 100)
        ledger.execute(100000)
        # seller_charge 从累计名义额扣已收费用，第二笔补收第一笔未能收取的 400 分。
        self.assertEqual(ledger.paid, 551)
        whole = Fees('Sell')
        whole.execute(100100)
        self.assertEqual(ledger.paid, whole.paid)
        ledger = Fees('Buy')
        ledger.execute(1100000)
        ledger.execute(1100000)
        self.assertEqual(ledger.paid, 572)

    def test_two_levels_in_one_observation(self):
        result = analyze(tape({16: [order(1), order(2, 'Sell'), order(3), order(4, 'Sell')],
                               17: [trade(1, 8, 1000), trade(9, 4, 1010, 100, 2, 1)],
                               18: [order(5), order(6, 'Sell')]}))['A']
        self.assertEqual(result['four_orders'], 1)
        self.assertEqual(result['four_both_filled'], 1)
        self.assertEqual(result['four_external_buy'], 100)
        self.assertEqual(result['four_external_sell'], 100)
