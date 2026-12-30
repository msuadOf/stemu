"""当日门槛与账户成本的复核必须覆盖实际退出。"""

import unittest
from cooldown import reconcile


class Check(unittest.TestCase):
    def test_entry_after_exit(self):
        rows = [(1, 0, 200, 2000, 6), (2, 1, 500, 5500, 8)]
        result = reconcile(300, 3000, rows, 1, 2)
        self.assertEqual(result["net_cents"], 486)
        self.assertEqual(result["cooldown_days"], 1)

    def test_loss_no_forced_cooldown_for_active(self):
        rows = [(2, 1, 100, 1000, 1)]
        self.assertEqual(reconcile(100, 1000, rows, 1, 2)["cooldown_days"], 0)

    def test_incomplete_cycle_rejected(self):
        rows = [(1, 0, 200, 2000, 6), (2, 1, 400, 5500, 8)]
        with self.assertRaises(ValueError):
            reconcile(300, 3000, rows, 1, 2)

    def test_mixed_day_rejected(self):
        rows = [(2, 0, 1, 10, 1), (2, 1, 101, 1000, 1)]
        with self.assertRaises(ValueError):
            reconcile(100, 1000, rows, 1, 2)
