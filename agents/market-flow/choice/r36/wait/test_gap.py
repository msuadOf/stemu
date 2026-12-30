"""验证跌价与复核反馈的相对顺序。"""

import unittest
from gap import roll, decision, jump, budget


class Risk(unittest.TestCase):
    def test_roll(self):
        self.assertAlmostEqual(roll(2001, 329, 230), 0.392046848415043)
        self.assertNotEqual(roll(2001, 329, 230), roll(2001, 328, 230))

    def test_wait_only_cross(self):
        self.assertEqual(
            decision(
                0.392046848415043,
                0.28788776983180875,
                0.16167664670658682,
                3227,
                3227,
                1,
                341,
            ),
            (False, True, False),
        )

    def test_original_cross(self):
        self.assertEqual(
            decision(
                0.275373994071367,
                0.2974840288262024,
                0.2934131736526946,
                3227,
                3227,
                1,
                360,
            ),
            (True, True, True),
        )

    def test_exact_bound(self):
        self.assertTrue(jump(18, 20, 1000, 990))
        self.assertFalse(jump(18, 20, 1000, 991))
        self.assertFalse(jump(135, 136, 1000, 990))

    def test_budget(self):
        self.assertEqual(budget(3227, 0.4), 1)
        self.assertEqual(budget(20000, 0.75), 8)
