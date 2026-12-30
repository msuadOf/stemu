"""R38 开盘估计信号审计的边界。"""
import unittest
from io import StringIO
from signals import assess, opening


class SignalsTest(unittest.TestCase):
    @staticmethod
    def bar(close, low, lower, upper, qty=100):
        return dict(close=close, low=low, lower=lower, upper=upper, qty=qty)

    def test_only_prior_active_bars_and_previous_bounds(self):
        rows = [self.bar(1000, 1000, 800, 1200), self.bar(900, 890, 800, 1200),
                self.bar(900, 900, 900, 1100, 0), self.bar(720, 720, 720, 1080),
                self.bar(800, 800, 648, 864)]
        self.assertEqual(list(assess(rows)), [(3, True, False, False, False),
                                              (4, True, False, False, False),
                                              (5, True, True, False, False)])

    def test_weak_close_and_upside(self):
        first = self.bar(1000, 1000, 900, 1100)
        cases = [(self.bar(930, 930, 900, 1100), (True, False, False, False)),
                 (self.bar(930, 929, 900, 1100), (False, False, False, False)),
                 (self.bar(1095, 929, 900, 1100), (False, False, True, False)),
                 (self.bar(1100, 929, 900, 1100), (False, False, True, True))]
        for second, expected in cases:
            self.assertEqual(list(assess([first, second, first])), [(3, *expected)])

    def test_no_opening_fill_does_not_count_as_flat_or_use_later_print(self):
        ticks = StringIO("day,code,tick,prev,last,qty\n"
                         "3,300260,10,1000,,0\n"
                         "3,300260,16,1000,900,100\n"
                         "4,300260,10,900,810,100\n")
        self.assertEqual(opening(ticks), {(3, "300260"): None, (4, "300260"): -90})

    def test_invalid_opening_cannot_be_a_price_drop(self):
        header = "day,code,tick,prev,last,qty\n"
        for row in ("3,300260,10,1000,0,100\n", "3,300260,10,1000,900,100\n" * 2):
            with self.assertRaises(ValueError):
                opening(StringIO(header + row))
