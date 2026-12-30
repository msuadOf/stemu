"""区分空仓段、实际观察与过线后的执行。"""

import unittest
from full import step_status, episode_status


class Check(unittest.TestCase):
    def test_exclusive_score_status(self):
        self.assertEqual(step_status(1999, 2000, "none", "-", "unused", 0), "below")
        self.assertEqual(step_status(2000, 2000, "none", "-", "missing", 0), "missing")
        self.assertEqual(step_status(2000, 2000, "none", "-", "unused", 0), "no_plan")
        self.assertEqual(
            step_status(2000, 2000, "Sell", "active", "unused", 0), "selling"
        )
        self.assertEqual(
            step_status(2000, 2000, "Buy", "RiskPressure", "unused", 0), "pressure"
        )
        self.assertEqual(step_status(2000, 2000, "Buy", "active", "unused", 1), "sent")
        self.assertEqual(
            step_status(2000, 2000, "Buy", "active", "unused", 0), "waiting"
        )

    def test_incompatible_submission(self):
        with self.assertRaises(ValueError):
            step_status(2000, 2000, "none", "-", "unused", 1)

    def test_censored_and_no_signal(self):
        self.assertEqual(
            episode_status(
                dict(entry_tick=0, sent=0, plan=0, strong=0, observations=0)
            ),
            "unobserved",
        )
        self.assertEqual(
            episode_status(
                dict(entry_tick=0, sent=0, plan=0, strong=0, observations=3)
            ),
            "below",
        )
        self.assertEqual(
            episode_status(
                dict(entry_tick=0, sent=0, plan=0, strong=1, observations=3)
            ),
            "no_plan",
        )
        self.assertEqual(
            episode_status(
                dict(entry_tick=0, sent=0, plan=1, strong=0, observations=3)
            ),
            "plan_only",
        )
        self.assertEqual(
            episode_status(
                dict(entry_tick=0, sent=1, plan=1, strong=1, observations=3)
            ),
            "not_filled",
        )
        self.assertEqual(
            episode_status(
                dict(entry_tick=12, sent=0, plan=0, strong=0, observations=3)
            ),
            "bought",
        )
