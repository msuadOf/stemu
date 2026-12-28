"""交易动机、外部成交、观察窗口及费用重放。"""
import unittest
from split import analyze, summary

T = 'InstitutionIntraday'
P = {'InstitutionPlan': {}}


def order(oid, side, motive, account=1, qty=100):
    return dict(type='order', fact={'kind': {'Submitted': dict(
        order=oid, account=str(account), side=side, qty=str(qty), motive=motive)}})


def trade(buy, sell, price, buyer=1, seller=2, qty=100):
    return dict(type='trade', buy_order=buy, sell_order=sell, price_cents=price,
                buyer=buyer, seller=seller, qty=qty)


def tape(events):
    yield dict(type='start', version=1, seed=7, days=1, codes=['A'], ticks_per_minute=1)
    for tick in range(1, 256):
        phase = ('CallAuction' if tick <= 10 else 'PreOpen' if tick <= 15 else
                 'Continuous' if tick <= 252 else 'ClosingAuction')
        fields = dict(tick=tick, date='2030-01-02', code='A', seed=7, phase=phase)
        for event in events.get(tick, []):
            yield dict(fields, **event)
        yield dict(fields, type='tick', last_cents=1000,
                   bar=dict(close=1010) if tick == 255 else None)
    yield dict(type='end', seed=7)


class Split(unittest.TestCase):
    def test_two_strategies_opposite_returns(self):
        row, = analyze(tape({
            1: [order(1,'Sell',P), order(2,'Buy','Other',2)],
            10: [trade(2,1,1020,2,1)],
            75: [order(3,'Buy',T), order(4,'Sell','Other',2), trade(3,4,1020)],
            76: [order(5,'Sell',P)],
            135: [order(6,'Buy',T)],
            136: [order(7,'Buy',T)]
        }))
        self.assertEqual(row['t_early_pnl'], -2501)
        self.assertEqual((row['p_first_sell'], row['p_next_sell'],row['t_next_buy']), (0,100,100))
        self.assertEqual((row['t_net'], row['p_net'], row['net']), (100,-100,0))
        self.assertEqual((row['p_pnl'],row['t_pnl'],row['pnl']), (448,-1501,-1053))
        stats = {r['group']: r for r in summary([row])}
        self.assertEqual(stats['loss_long']['opposite'], 1)
        self.assertEqual(stats['loss_long']['early_opposite'], 1)

    def test_self_fee_without_inventory(self):
        row, = analyze(tape({16:[order(1,'Buy',T), order(2,'Sell',P), trade(1,2,1000,1,1)]}))
        self.assertEqual((row['t_net'],row['p_net'],row['fees'],row['pnl']), (0,0,1052,-1052))
        self.assertEqual(row['t_external'] + row['p_external'], 0)

    def test_partial_fill_in_closing_auction(self):
        row, = analyze(tape({
            16:[order(1,'Buy',P,qty=200),order(2,'Sell','Other',2),trade(1,2,1000)],
            255:[order(3,'Sell','Other',2),trade(1,3,1000)]}))
        self.assertEqual((row['p_early_net'],row['p_early_pnl']), (100,-501))
        self.assertEqual((row['p_net'],row['p_fees'],row['p_pnl']), (200,502,1498))

    def test_missing_or_inconsistent_order(self):
        with self.assertRaises(ValueError):
            analyze(tape({16:[trade(1,2,1000)]}))
        with self.assertRaises(ValueError):
            analyze(tape({16:[order(1,'Buy',P),order(2,'Sell',T,2),trade(1,2,1000,2,1)]}))

    def test_incomplete_day(self):
        with self.assertRaises(ValueError):
            analyze(list(tape({}))[:-2])
