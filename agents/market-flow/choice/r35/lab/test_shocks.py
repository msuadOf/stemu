"""分清同一主动单扫档、同拍换单、跨拍跳价及成交前买卖价差。"""

from unittest import TestCase
from shocks import shock


class ShockTests(TestCase):
    def test_split(self):
        self.assertEqual(shock((20, 1, 101), (20, 1, 100)), None)
        self.assertEqual(shock((20, 1, 100), (20, 1, 101)), "sweep")
        self.assertEqual(shock((20, 1, 100), (20, 2, 101)), "same_tick")
        self.assertEqual(shock((20, 1, 100), (21, 2, 101)), "later")
        self.assertIsNone(shock((135, 1, 100), (136, 2, 101)))
        with self.assertRaises(ValueError):
            shock((20, 1, 100), (21, 1, 101))

    def test_sweep_reuses_order_arrival_book(self):
        from shocks import verify_quote

        verify_quote("sweep", "B", 968, 947, 954)
        verify_quote("sweep", "S", 944, 947, 954)
        for kind, side, price in [
            ("sweep", "B", 952),
            ("sweep", "S", 948),
            ("later", "B", 968),
        ]:
            with self.assertRaises(ValueError):
                verify_quote(kind, side, price, 947, 954)
