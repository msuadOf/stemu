import unittest
from pathlib import Path
from subprocess import CalledProcessError
from tempfile import TemporaryDirectory

from replay import activity, check_guard, divergence, selected_events, worst_drop


class Replay(unittest.TestCase):
    def test_guard_and_budget(self):
        sell = "TG38,1607,3,525,Sell,1013,1158,1167,1013,1160,500".split(",")
        check_guard(sell)
        check_guard("TG38,1607,3,525,Buy,1160,1015,1013,1013,1160,500".split(","))
        for pos, wrong in ((4, "Bid"), (5, "1014"), (6, "1157")):
            bad = sell.copy()
            bad[pos] = wrong
            with self.assertRaises(ValueError):
                check_guard(bad)

    def test_consecutive_trades_include_same_tick(self):
        rows = [
            "O,7,67,3,S,R,P,100,131,515,43,67,1167,1,2".split(","),
            "O,7,77,3,S,R,T,300,78,525,44,77,1013,3,4".split(","),
            "O,7,77,3,S,R,T,100,79,525,44,77,1006,5,6".split(","),
        ]
        self.assertEqual(worst_drop(rows)[1:], (67, 77, 1167, 1013, "T", 300))
        self.assertEqual(worst_drop(rows[1:])[1:], (77, 77, 1013, 1006, "T", 100))
        self.assertIsNone(worst_drop(rows[:1]))
        self.assertIsNone(worst_drop(rows[::-1]))

    def test_first_changed_minute_is_not_first_different_trade(self):
        base = [["7", "date", "600101", "67", "1103", "1167", "100", "116700", "1013"]]
        alt = [base[0][:-1] + ["1014"]]
        self.assertEqual(divergence(base, alt), (7, 67, "600101"))
        self.assertIsNone(divergence(base, alt, trade=True))
        with self.assertRaises(ValueError):
            divergence(base, [])

    def test_absent_trade_and_missing_log_are_distinct(self):
        with TemporaryDirectory() as parent:
            log = Path(parent) / "fixture.log"
            log.write_text("O,7,10,3,A,R,R,1400,210,78,1,4,1098,1,2\n")
            self.assertEqual(selected_events(log), [])
            log.unlink()
            with self.assertRaises(CalledProcessError):
                selected_events(log)

    def test_jump_over_lunch_is_excluded_even_if_first_minute_is_empty(self):
        morning = "O,7,135,3,S,R,P,100,131,515,43,135,1167,1,2".split(",")
        afternoon = "O,7,137,3,S,R,T,300,78,525,44,137,1013,3,4".split(",")
        self.assertIsNone(worst_drop([morning, afternoon]))
        morning[2] = "136"
        self.assertEqual(worst_drop([morning, afternoon])[1:3], (136, 137))

    def test_stock_day_coverage_deduplicates_same_minute(self):
        trades = [
            "O,7,77,3,S,R,T,300,78,525,44,77,1013,3,4".split(","),
            "O,7,77,3,S,R,T,100,79,525,44,77,1006,5,6".split(","),
        ]
        self.assertEqual(activity(trades), (2, 1, 400, 400, 0))
        self.assertEqual(activity([]), (0, 0, 0, 0, 0))
        trades[0][8] = trades[0][9]
        self.assertEqual(activity(trades)[-1], 1)
