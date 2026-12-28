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
