"""R23 单股逐拍重放核对。"""

import unittest
from fall import Book, inventory, origin


def submitted(order, owner, side, qty):
    return {
        "Submitted": {
            "order": order,
            "account": owner,
            "side": side,
            "qty": qty,
            "motive": {
                "Retail": {"action": "Exit", "style": "Panic", "reason": "PositionRisk"}
            },
        }
    }


class Check(unittest.TestCase):
    def setUp(self):
        self.book = Book()
        self.book.apply(1, submitted(7, 3, "Sell", 300))

    def test_depth_links_to_account_and_remaining(self):
        self.book.apply(2, {"Filled": {"order": 7, "account": 3, "qty": 100}})
        self.assertEqual(self.book.audit([[7, 3, "Sell", 950, 200]], 950)["R"], 200)
        self.assertEqual(self.book.audit([[7, 3, "Sell", 950, 200]], 900)["R"], 0)
        for invalid in [
            [],
            [[7, 3, "Sell", 950, 300]],
            [[7, 5, "Sell", 950, 200]],
            [[7, 3, "Buy", 950, 200]],
        ]:
            with self.assertRaises(ValueError):
                self.book.audit(invalid, 950)

    def test_duplicate_and_overfill(self):
        for event in (
            submitted(7, 3, "Sell", 300),
            {"Filled": {"order": 7, "account": 3, "qty": 301}},
            {"Terminated": {"order": 7, "account": 3, "qty": 10}},
        ):
            with self.assertRaises(ValueError):
                self.book.apply(2, event)

    def test_leg_is_distinct_from_aggressor(self):
        self.book.apply(2, submitted(8, 4, "Buy", 100))
        f = {
            "Execution": {
                "taker": 8,
                "maker": 7,
                "price_cents": 950,
                "qty": 100,
                "side": "Buy",
            }
        }
        self.assertEqual(
            self.book.apply(2, f), ["B", "R", "R", 100, 4, 3, 2, 1, 950, 8, 7]
        )
        f["Execution"]["side"] = None
        self.assertEqual(self.book.apply(2, f)[0], "A")

    def test_overnight_only(self):
        self.assertEqual(inventory({501: 500}, {501: 400}, {501: 500}), {501: 400})
        with self.assertRaises(ValueError):
            inventory({501: 500}, {501: 400}, {501: 600})

    def test_reject_invalid_motive(self):
        with self.assertRaises(ValueError):
            origin(None)

    def test_opening_threshold_is_not_a_daily_limit(self):
        from fall import closing_signal

        self.assertTrue(closing_signal(5229, 4818, 4818))
        self.assertFalse(closing_signal(5229, 4818, 4817))
        self.assertFalse(closing_signal(5564, 5446, 5160))
        self.assertTrue(closing_signal(4336, 3903, 3902))

    def test_actual_price_and_first_seller(self):
        self.assertEqual(self.book.audit([[7, 3, "Sell", 950, 300]], 950)["panic"], 300)
        self.assertEqual(self.book.audit([[7, 3, "Sell", 951, 300]], 950)["panic"], 0)
