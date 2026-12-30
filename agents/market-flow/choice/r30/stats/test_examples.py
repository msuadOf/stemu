"""检查跳价实成与主动跨档委托能否由原始记录定位。"""

import unittest
from examples import find


def order(tick, price, bo, so, side="B", buyer=505, seller=513):
    return tick, side, "P", "T", 100, buyer, seller, tick, tick, price, bo, so


class TestExamples(unittest.TestCase):
    def test_jump_between_distinct_orders(self):
        points = [order(135, 100, 3, 2), order(136, 200, 5, 7), order(136, 225, 6, 12)]
        example = find(points, "jump_max_bp", 1250)
        self.assertEqual((example["first_order"], example["last_order"]), (5, 6))
        self.assertIsNone(example["active_qty"])
        with self.assertRaises(ValueError):
            find(points, "jump_max_bp", 10_000)

    def test_cross_does_not_count_passive_remainder(self):
        points = [order(16, 200, 1, 3), order(16, 225, 1, 5), order(16, 225, 1, 7, "S")]
        example = find(points, "spread_max_bp", 1250)
        self.assertEqual(
            (example["first_order"], example["last_order"], example["active_qty"]),
            (1, 1, 200),
        )
        self.assertEqual(find(points, "levels_max", 2), example)

    def test_sell_order_uses_seller_id(self):
        points = [order(17, 100, 2, 8, "S"), order(17, 98, 3, 8, "S")]
        example = find(points, "spread_max_bp", 200)
        self.assertEqual(
            (example["last_owner"], example["last_motive"], example["last_order"]),
            (513, "T", 8),
        )

    def test_ignore_own_and_auction(self):
        points = [order(10, 200, 5, 3, "A"), order(16, 100, 5, 7, seller=505)]
        with self.assertRaises(ValueError):
            find(points, "levels_max", 1)


class Alternate(unittest.TestCase):
    def test_matched_reference(self):
        from pathlib import Path
        from examples import source_path

        r = Path("/example/r30")
        self.assertEqual(
            source_path(r, "main", "200", "matched-trend"), r / "matched-trend/arm-316"
        )
        self.assertEqual(source_path(r, "main", "original", "base"), r / "base/arm-16")
        self.assertEqual(
            source_path(r, "matched-trend", "200", "matched-trend"),
            r / "matched-trend/arm-317",
        )
        self.assertEqual(
            source_path(r, "ask", "200", "base"), r.parent / "astra-r29/trial/arm-317"
        )
