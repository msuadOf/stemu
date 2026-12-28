"""检查五连跌观察时点、截尾、主动方向和个人双边成交。"""
import unittest

from rebound import Day, windows


def daily(prices):
    return [dict(date=i, qty=int(x is not None), prev=prices[i-1], close=x)
            for i, x in enumerate(prices) if i]


class Cases(unittest.TestCase):
    def test_overlaps_and_followup(self):
        a, b = list(windows(daily([10,9,8,7,6,5,4,6,7,3])))
        self.assertEqual((a['streak'], a['up'], a['next_up']), (5, False, None))
        self.assertEqual((b['streak'], b['up'], b['next_up'], b['hold2']), (6, True, True, False))

    def test_tail_and_no_trade(self):
        rows = daily([10,9,8,7,6,5,6,6,7])
        self.assertEqual(list(windows(rows[:-2]))[0]['next_up'], None)
        rows[-2]['qty'] = 0
        self.assertIsNone(list(windows(rows))[0]['hold2'])
        rows[2]['qty'] = 0
        self.assertEqual(list(windows(rows)), [])

    def test_active_and_both(self):
        day = Day()
        for i, owner, side in [(1, 1, 'Buy'), (2, 2, 'Sell'), (3, 1, 'Sell'), (4, 3, 'Buy')]:
            day.order(dict(order=i, account=owner, side=side, motive='InstitutionIntraday', qty=500))
        day.trade(dict(buyer=1, seller=2, buy_order=1, sell_order=2, side='Sell', qty=300, price_cents=101))
        day.trade(dict(buyer=3, seller=1, buy_order=4, sell_order=3, side='Buy', qty=200, price_cents=103))
        day.trade(dict(buyer=1, seller=1, buy_order=1, sell_order=3, side='Buy', qty=100, price_cents=101))
        data = day.result()
        self.assertEqual((data['external'], data['active_buy'], data['t_both']), (500, 200, 1))
        self.assertEqual((data['t_matched'], data['t_passive_matched']), (200, 200))
        with self.assertRaises(ValueError):
            day.trade(dict(buyer=9, seller=2, buy_order=1, sell_order=2, side='Buy', qty=1))

    def test_last_plan_score_per_person(self):
        day = Day()
        for i, owner, score in [(1, 1, 500), (2, 1, -500), (3, 2, 300)]:
            day.order(dict(order=i, account=owner, side='Buy', qty=100, motive={
                'InstitutionPlan': dict(opinion=dict(signal_score_bp=score))}))
        self.assertEqual((day.result()['positive'], day.result()['negative']), (1, 1))

    def test_account_overlap_and_passive_spread(self):
        day = Day()
        for i, owner, side in [(1, 1, 'Buy'), (2, 2, 'Sell'), (3, 1, 'Sell'), (4, 3, 'Buy')]:
            day.order(dict(order=i, account=owner, side=side, motive='InstitutionIntraday', qty=300))
        day.snapshot()
        day.trade(dict(buyer=1, seller=2, buy_order=1, sell_order=2, side='Sell',
                       qty=300, price_cents=101))
        day.trade(dict(buyer=3, seller=1, buy_order=4, sell_order=3, side='Buy',
                       qty=200, price_cents=103))
        day.snapshot()
        day.cancel(dict(order=3, account=1, qty=100))
        self.assertEqual(day.result()['t_dual_minutes'], 1)
        self.assertEqual(day.result()['passive_gross_cents'], 400)
        with self.assertRaises(ValueError):
            day.cancel(dict(order=4, account=3, qty=200))

    def test_sell_first_fifo_shares_and_price_loss(self):
        day = Day()
        day.passive_fill(1, 'Sell', 100, 110)
        day.passive_fill(1, 'Sell', 200, 100)
        day.passive_fill(1, 'Buy', 250, 105)
        day.passive_fill(2, 'Buy', 100, 80)
        self.assertEqual(day.result()['t_passive_matched'], 250)
        self.assertEqual(day.result()['passive_gross_cents'], -250)

    def test_archive(self):
        import csv
        from pathlib import Path
        with Path(__file__).with_name('windows.csv').open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len({(r['seed'],r['date'],r['code']) for r in rows}), 785)
        self.assertEqual(sum(r['up'] == 'True' for r in rows), 42)
        self.assertEqual(sum(r['next_up'] == 'True' for r in rows), 15)
        self.assertEqual(sum(r['hold2'] == 'True' for r in rows), 19)
        traced = [r for r in rows if r['external']]
        self.assertEqual(len(traced), 262)
        for row in traced:
            self.assertLessEqual(int(row['t_passive_matched']), int(row['t_matched']))
            self.assertLessEqual(int(row['active_buy']), int(row['external']))
            self.assertLessEqual(int(row['t_dual_minutes']), 237)
