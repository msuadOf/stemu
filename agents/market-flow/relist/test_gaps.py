"""盘口缺档按拍末连续区间观察，拍内补回不计。"""
from unittest import TestCase
from gaps import SideGap

class TestGap(TestCase):
    def test_carry_and_end(self):
        g = SideGap()
        self.assertEqual(g.close(False), ('initial', True))
        self.assertEqual(g.close(False), ('initial', False))
        g.quote(True, 'order')
        self.assertIsNone(g.close(True))
        g.quote(False, 'trade')
        self.assertEqual(g.close(False), ('trade', True))
        g.quote(True, 'order')
        g.quote(False, 'cancel')
        self.assertEqual(g.close(False), ('trade', False))

    def test_last_transition_and_inconsistent_quote(self):
        g = SideGap()
        g.quote(True, 'order')
        g.close(True)
        g.quote(False, 'cancel')
        g.quote(True, 'order')
        g.quote(False, 'trade')
        g.quote(False, 'order')
        self.assertEqual(g.close(False), ('trade', True))
        with self.assertRaises(ValueError):
            g.close(True)

    def test_limit_and_two_sided_absence(self):
        from gaps import state
        row = dict(upper=1100, lower=900, bids=[[1100, 100]], asks=[])
        self.assertEqual(state(row, 'ask'), 'limit')
        self.assertEqual(state(dict(row, bids=[[1099, 100]]), 'ask'), 'inside')
        self.assertEqual(state(dict(row, bids=[]), 'ask'), 'empty')
        self.assertEqual(state(dict(row, bids=[], asks=[[900, 100]]), 'bid'), 'limit')

    def test_opening_period(self):
        from gaps import period
        self.assertEqual([period(t) for t in (16, 17, 20, 21, 252)],
                         ['first', 'next4', 'next4', 'later', 'later'])

    def test_boundary_snapshot_disagreement_is_separate(self):
        g = SideGap()
        g.quote(True, 'order')
        with self.assertRaises(ValueError):
            g.close(False, tick=251)
        self.assertEqual(g.close(False, tick=252), ('boundary_snapshot', True))
        with self.assertRaises(ValueError):
            g.close(True, tick=252)

    def test_boundary_during_existing_gap_does_not_restart_it(self):
        g = SideGap()
        self.assertEqual(g.close(False), ('initial', True))
        g.quote(True, 'order')
        self.assertEqual(g.close(False, tick=252), ('boundary_snapshot', False))
