"""检查初选与最终决策是否属于同一观察，禁止把未分类静默归给一个猜测的分支。"""

import unittest

from detail import validate, trace


class DetailTest(unittest.TestCase):
    def test_split_no_signal(self):
        value = trace("R29F,21,50,4,Watch,NoSignal,arrival_short")
        self.assertEqual(value, ((21, 50), (4, "Watch", "NoSignal", "arrival_short")))
        with self.assertRaises(ValueError):
            trace("R29F,21,50,4,Watch,NoSignal,unknown")

    def test_dont_invent_fear(self):
        with self.assertRaises(ValueError):
            trace("R29F,21,50,4,Hold,PositionRisk,knife")
        with self.assertRaises(ValueError):
            trace("R29F,21,50,4,Hold,NoSignal,empty")

    def test_reject_missing_choice(self):
        with self.assertRaises(ValueError):
            validate({(21, 50): (4, "Hold", "NoSignal", "style")}, {}, {})

    def test_reject_changed_scoring(self):
        k = (21, 50)
        init = {k: (4, "Hold", "NoSignal", "style")}
        with self.assertRaises(ValueError):
            validate(
                init,
                {k: "R29R,21,50,4,Hold,NoSignal,X"},
                {k: "R29R,21,50,4,Hold,NoSignal,0"},
            )
