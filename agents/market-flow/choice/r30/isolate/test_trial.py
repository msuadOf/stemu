"""重放必须到复核前一拍完全相同，并且只改变一个实际事件。"""

import unittest
from trial import event_id, first_reentry, saved_before


class TrialTests(unittest.TestCase):
    def test_event(self):
        self.assertEqual(
            event_id(11, dict(tick=20, order=12884909382)), "2570,12884909382"
        )

    def test_same_plan(self):
        original = dict(
            tick=16, order=10, source="P", side="Sell", account=1, plan="31", day=11
        )
        rows = [
            original,
            dict(original, tick=22, order=20, plan="32"),
            dict(original, tick=21, order=22, account=2),
            dict(original, tick=28, order=25),
            dict(original, tick=29, order=26),
        ]
        self.assertEqual(first_reentry(rows, original, 20)["order"], 25)
        self.assertIsNone(first_reentry(rows[:3], original, 20))

    def test_before(self):
        lines = ["day,tick,stock\n", "1,255,1\n", "2,10,1\n", "2,11,2\n"]
        self.assertEqual(list(saved_before(lines, 2, 11)), lines[:3])
