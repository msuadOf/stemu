"""只用撤单之前已知的做 T 经历，不重复算同一账户同侧的撤单。"""
import unittest
from cohorts import classify


class CohortTest(unittest.TestCase):
    def test_first_per_side(self):
        key = dict(seed='7', date='2030-01-02', code='000812', account='1')
        account = dict(**key, early_net=100, early_pnl=-500, early_external=100)
        cancel = dict(**key, old_side='Buy', cancel_tick=76, same_t_wait='6')
        events = [dict(cancel, cancel_tick=75), cancel, dict(cancel, cancel_tick=78, same_t_wait='4'),
                  dict(cancel, old_side='Sell', same_t_wait=''), dict(cancel, cancel_tick=248)]
        rows = list(classify('test', [account], events))
        self.assertEqual([(r['side'],r['n'],r['within5'],r['missing']) for r in rows],
                         [('Buy',1,0,0),('Sell',1,0,1)])
        self.assertEqual(rows[0]['result'], 'loss')
        self.assertEqual(rows[0]['inventory'], 'long')

    def test_missing_account(self):
        with self.assertRaises(ValueError):
            list(classify('test', [], [dict(seed=1, date='d', code=1, account=1,
                                            old_side='Buy', cancel_tick=80, same_t_wait=1)]))
