"""同日撤停判断与量价独立复核。"""

import unittest
from resume import decision, invalidation


class Cases(unittest.TestCase):
    def test_invalidation(self):
        self.assertEqual(invalidation(0, 1, -3300, -5000, 1000), "overnight")
        self.assertEqual(invalidation(0, 0, -3300, 0, 1000), "reversed")
        self.assertEqual(invalidation(0, 0, -3300, -4300, 1000), "worse")
        self.assertIsNone(invalidation(1, 1, -3300, -4299, 1000))
        with self.assertRaises(ValueError):
            invalidation(1, 0, -3300, 0, 1000)

    def test_partial(self):
        self.assertEqual(
            decision(None, 0, 250, 1, 1399, 1110, 500, 1000), ("clip", 200, 1, 0)
        )
        self.assertEqual(
            decision(None, 0, 0, 0, 1399, 1110, 500, 1000), ("allow", 500, 1, 0)
        )
        self.assertEqual(
            decision(None, 0, 999, 500, 1101, 1110, 500, 1000), ("satisfied", 0, 1, 0)
        )
        self.assertEqual(
            decision(None, 0, 999, 500, 1111, 1110, 500, 1000), ("residual", 0, 1, 0)
        )

    def test_wait(self):
        self.assertEqual(
            decision(None, 0, 1000, 20, 1399, 1110, 500, 1000), ("wait", 0, 1, 1)
        )
        self.assertEqual(
            decision(None, 1, 1000, 20, 1399, 1110, 500, 1000), ("clip", 200, 1, 1)
        )
        self.assertEqual(
            decision(None, 1, 1000, 20, 1399, 1110, 0, 1000), ("reset", 0, 1, 0)
        )
        self.assertEqual(
            decision("worse", 1, 1200, 20, 1399, 1110, 500, 1000), ("worse", 500, 0, 0)
        )

    def test_invalid(self):
        with self.assertRaises(ValueError):
            decision(None, 1, 1000, 3, 90, 0, 100, 1000)

    def test_first_event(self):
        from resume import expiry

        # 先撤停又转正，随后再跌破卖线。跨日后仍按第一次目标失效归因。
        scores = [(111, -2900), (120, -1300), (124, 24), (261, -4200)]
        self.assertEqual(expiry(-2900, -4200, 1000, 120, 261, scores), "reversed")
        self.assertEqual(
            expiry(-2900, -4200, 1000, 120, 261, scores[:2] + scores[3:]), "overnight"
        )
        self.assertEqual(
            expiry(-2900, -2200, 1000, 120, 123, scores[:2] + [(123, -2200)]), "live"
        )

    def test_pivot(self):
        from resume import price_pivot

        # 原始量价分下降不代表对综合卖线具有决定性。
        now = [None, -5000, -7000, None, None]
        self.assertTrue(price_pivot(now, [0, 1000, 9000, 0, 0], 0, 2000))
        self.assertFalse(price_pivot(now, [0, 9000, 1000, 0, 0], 0, 2000))
        self.assertEqual(now[2], -7000)
