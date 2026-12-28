"""检验真实撤单、首笔再申报及外部成交之间的委托身份和时序。"""
import unittest

from flow import Day, analyze, summarize


T = 'InstitutionIntraday'
PLAN = {'InstitutionPlan': {}}


class Flow(unittest.TestCase):
    def setUp(self):
        self.day = Day()

    def submit(self, oid, tick, side='Buy', account=1, motive=T):
        self.day.submit(tick, dict(order=oid, account=str(account), side=side,
                                   qty='300', motive=motive))

    def cancel(self, oid, tick, qty=300, reason='Voluntary'):
        self.day.cancel(tick, dict(order=oid, account='1', qty=str(qty), reason=reason))

    def trade(self, tick, buy, sell, qty, buyer=1, seller=2):
        self.day.trade(dict(tick=tick, buy_order=buy, sell_order=sell,
                            qty=qty, buyer=buyer, seller=seller))

    def records(self):
        return list(self.day.records(7, '2030-01-02', '000812'))

    def test_partial_cancel_other_owner_and_plan(self):
        self.submit(1, 20)
        self.submit(2, 21, 'Sell', 2)
        self.trade(21, 1, 2, 100)
        self.cancel(1, 22, 200)
        self.submit(3, 24, account=2)
        self.submit(4, 25, 'Sell', motive=PLAN)
        self.submit(5, 25)
        self.trade(25, 5, 4, 100, seller=1)
        self.trade(27, 3, 4, 100, buyer=2, seller=1)
        self.trade(255, 3, 4, 100, buyer=2, seller=1)
        r, = self.records()
        self.assertEqual((r['old_external'], r['cancel_qty']), (100, 200))
        self.assertEqual((r['wait'], r['next_kind'], r['direction']), (3, 'plan', 'opposite'))
        self.assertEqual((r['first_fill_wait'], r['external']), (5, 200))

    def test_several_cancellations_to_same_order_count_its_fills_once(self):
        self.submit(1, 20)
        self.submit(2, 21)
        self.cancel(1, 24)
        self.cancel(2, 24)
        self.submit(3, 24)
        self.submit(4, 25, 'Sell', 2)
        self.trade(25, 3, 4, 200)
        rows = self.records()
        self.assertEqual([r['direction'] for r in rows], ['same', 'same'])
        self.assertEqual([r['wait'] for r in rows], [0, 0])
        total = summarize(rows)
        self.assertEqual((total['cancelled'], total['next_orders'], total['filled'],
                          total['external']), (2, 1, 1, 200))

    def test_expiry_is_not_cancellation_and_missing_next_is_censored(self):
        self.submit(1, 20)
        self.submit(2, 21, motive=PLAN)
        self.submit(3, 22)
        self.cancel(2, 23)
        self.cancel(1, 252)
        self.cancel(3, 255, reason='DayEnd')
        r, = self.records()
        self.assertEqual((r['next_kind'], r['wait'], r['remaining_ticks']), ('censored', '', 3))

    def test_unknown_cancel_quantity_or_trade_owner_fails(self):
        self.submit(1, 20)
        self.submit(2, 21, 'Sell', 2)
        with self.assertRaises(ValueError):
            self.cancel(1, 22, 100)
        with self.assertRaises(ValueError):
            self.trade(22, 1, 2, 100, buyer=3)

    def test_incomplete_day_fails(self):
        h = dict(type='start', version=1, seed=7, days=1, codes=['000812'], ticks_per_minute=1)
        with self.assertRaises(ValueError):
            analyze([h, dict(type='end', seed=7)])

    def test_same_side_intraday_return_can_follow_the_first_plan(self):
        self.submit(1, 20)
        self.cancel(1, 21)
        self.submit(2, 22, 'Sell', motive=PLAN)
        self.submit(3, 23, motive=PLAN)
        self.submit(4, 24, 'Sell')
        self.submit(5, 32)
        self.submit(6, 33, 'Sell', 2)
        self.trade(34, 5, 6, 100)
        r, = self.records()
        self.assertEqual((r['next_order'], r['same_t_order'], r['same_t_wait']), (2, 5, 11))
        total = summarize([r])
        self.assertEqual((total['same_t_orders'], total['same_t_filled'],
                          total['same_t_external']), (1, 1, 100))

    def test_no_same_side_intraday_by_close(self):
        self.submit(1, 20)
        self.cancel(1, 21)
        self.submit(2, 23, 'Sell', motive=PLAN)
        total = summarize(self.records())
        self.assertEqual((total['censored'], total['same_t_censored']), (0, 1))

    def test_no_cancellations_retains_event_schema(self):
        from flow import write_events
        import io
        out = io.StringIO()
        write_events(out, [])
        self.assertIn('same_t_order', out.getvalue().splitlines()[0].split(','))

    def test_reproduce_coord(self):
        import csv
        import gzip
        from pathlib import Path
        root = Path(__file__).resolve().parent / 'coord'
        with gzip.open(root/'events.csv.gz', 'rt') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows), len({(r['seed'], r['date'], r['code'], r['old_order'])
                                         for r in rows}))
        with (root/'summary.csv').open() as f:
            totals = list(csv.DictReader(f))
        self.assertEqual([r['seed'] for r in totals], ['7','13','42','89','503','607','709','all'])
        for total in totals:
            seed = total.pop('seed')
            part = [r for r in rows if seed == 'all' or r['seed'] == seed]
            self.assertEqual(total, {k: str(v) for k, v in summarize(part).items()})
