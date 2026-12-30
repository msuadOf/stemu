"""旧样本与留出样本分别核对成交路径。"""

from unittest import TestCase
from case import trajectory


class Case(TestCase):
    def test_consecutive_and_rebound(self):
        rows = [
            dict(code="300260", prev=100, close=98, lower=80),
            dict(code="300260", prev=98, close=96, lower=78),
            dict(code="300260", prev=96, close=97, lower=77),
        ]
        self.assertEqual(
            trajectory(rows), dict(start=100, end=97, decline=2, lower_close=0)
        )
        rows[2]["prev"] = 95
        with self.assertRaises(ValueError):
            trajectory(rows)

    def test_auction_and_order_changes_are_signed_cents(self):
        from case import step

        self.assertEqual(
            step("O,1,10,2,A,R,P,100,33,502,1,3,980,234,123", 1000), ("opening", -20)
        )
        self.assertEqual(
            step("O,2,74,2,S,R,R,600,267,230,60,74,2867,8589937864,8589937956", 3227),
            ("S_R", -360),
        )
        self.assertEqual(
            step("O,2,75,2,B,H,R,100,527,230,75,74,2867,8589937867,8589937956", 2867),
            ("B_H", 0),
        )
        self.assertEqual(
            step("O,2,255,2,A,R,R,100,267,230,254,251,3000,123,456", 2867),
            ("closing", 133),
        )
        with self.assertRaises(ValueError):
            step("O,2,80,2,A,R,R,100,267,230,79,79,3200,123,456", 3200)
