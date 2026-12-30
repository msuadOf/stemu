import unittest
from pathlib import Path
from report import jobs, check_flow, case_stats


class Evidence(unittest.TestCase):
    def test_replay(self):
        tasks = [t for b in ("seeds", "confirm") for t in jobs(Path("/tmp/run"), b)]
        self.assertEqual((len(tasks), len(set(tasks))), (70, 70))
        self.assertEqual(sum("wait_budget" in t[1] for t in tasks), 14)
        self.assertIn(
            (
                Path("/tmp/run"),
                "confirm/combo",
                "../astra-r37/confirm/combo",
                16,
                536622037,
            ),
            tasks,
        )
        with self.assertRaises(ValueError):
            jobs(Path("/tmp/run"), "wrong")

    def test_percent(self):
        r = dict(
            t_orders="3",
            t_filled="1",
            t_active="1",
            t_same_passive="0",
            t_later="0",
            t_close="0",
            t_pct="33.3333",
        )
        check_flow(r)
        with self.assertRaises(ValueError):
            check_flow(dict(r, t_pct="33"))
        with self.assertRaises(ValueError):
            check_flow(dict(r, t_close="1"))

    def test_zero_day(self):
        daily = [
            dict(close="10", lower="10", qty="0"),
            dict(close="10", lower="10", qty="30"),
        ]
        result = case_stats(daily)
        self.assertEqual((result["no_volume"], result["at_lower"]), (1, 1))
