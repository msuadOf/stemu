"""以回放日志校验机构做 T 每次旧单排队反馈的因果次序。"""

import unittest
from t_queue import Order, price, priority, streak


class Queue(unittest.TestCase):
    def test_replay_budget(self):
        self.assertEqual(price(True, 990, 1010, 5, 500, False), 1000)
        self.assertEqual(price(True, 990, 1010, 5, 500, True), 1003)
        self.assertEqual(price(False, 1010, 990, 5, 500, True), 997)
        with self.assertRaises(ValueError):
            price(True, 990, 1010, -1, 500, True)
        with self.assertRaises(ValueError):
            price(True, 990, 980, 1, 500, True)

    def test_residual(self):
        order = Order(1, 20, 502, 3, True, 998, 1000)
        order.fill(20, 200)
        order.fill(28, 300)
        order.close(35, 500)
        self.assertEqual(order.left(20), 0)
        self.assertEqual(order.left(21), 800)
        self.assertEqual(order.left(28), 800)
        self.assertEqual(order.left(29), 500)
        self.assertEqual(order.left(35), 500)
        self.assertEqual(order.left(36), 0)
        self.assertEqual(order.first, 20)

    def test_priority(self):
        early = Order(1, 20, 500, 0, False, 999, 1000)
        late = Order(2, 21, 500, 0, False, 998, 1000)
        same = Order(3, 22, 500, 0, False, 998, 1000)
        late.fill(28, 1000)
        orders = [early, same, late]
        self.assertEqual(priority(orders, 24), late)
        self.assertEqual(priority(orders, 28), late)
        self.assertEqual(priority(orders, 29), same)
        self.assertIsNone(priority([], 24))

    def test_bad_fill_or_terminal(self):
        order = Order(1, 20, 502, 3, True, 998, 1000)
        with self.assertRaises(ValueError):
            order.fill(20, 1100)
        with self.assertRaises(ValueError):
            order.close(20, 500)

    def test_quiet(self):
        self.assertEqual(streak(135, 9, 0, 1, 2), 10)
        self.assertEqual(streak(136, 9, 0, 1, 2), 1)
        self.assertEqual(streak(270 + 1, 9, 0, 1, 2), 1)
        self.assertEqual(streak(137, 9, 1, 1, 2), 0)
        self.assertEqual(streak(137, 9, 0, 0, 2), 0)

    def test_reconstruct_changed_passive_and_actual_taker(self):
        from t_queue import summarize

        old = Order(1, 20, 502, 3, True, 994, 1000)
        old.fill(22, 100)
        old.close(255, 900)
        old.reason = "DayEnd"
        x = Order(2, 25, 502, 3, True, 1000, 300, before_bid=990, before_ask=999)
        x.fill(25, 300)
        orders = {1: old, 2: x}
        silent = {(20, 3): (0, True), (25, 3): (0, False)}
        k = 25, 3, 502, True
        event = (20, 900, 990, 1000, 995, 1015, 1010, 500, 0)
        n, _, _ = summarize(orders, {k: event}, silent, False)
        self.assertEqual(
            (
                n["sent"],
                n["changed_arrival_cross"],
                n["changed_carry"],
                n["improved_top"],
            ),
            (1, 1, 1, 1),
        )
        with self.assertRaises(ValueError):
            summarize(orders, {k: (20, 901, *event[2:])}, silent, False)

    def test_visible_competition(self):
        from t_queue import update_price

        self.assertEqual(
            update_price(True, 990, 1010, 5, 500, False, (995, 600, 500)), 1002
        )
        self.assertEqual(update_price(True, 990, 1010, 5, 500, False, ()), 1000)
        with self.assertRaises(ValueError):
            update_price(True, 990, 1010, 5, 500, False, (995, 500, 500))
        with self.assertRaises(ValueError):
            update_price(True, 990, 1010, 5, 500, False, (995, 500))

    def test_trade_id_is_side_not_aggressor(self):
        from t_queue import execution

        x = Order(11, 20, 502, 0, True, 991, 100)
        trade = {
            "maker": 12,
            "taker": 11,
            "price_cents": "991",
            "side": "Sell",
            "qty": "100",
            "code": 0,
        }
        with self.assertRaises(ValueError):
            execution({11: x}, 22, dict(trade, maker=11, taker=12))
        execution({11: x}, 22, trade)
        self.assertEqual(x.first, 22)

    def test_daily_zero_and_opening(self):
        from t_queue import zero_days

        rows = [dict(day=14, code="600101", qty=0, tick=t) for t in range(1, 256)]
        self.assertEqual(zero_days(rows), {(14, 3)})
        rows[9]["qty"] = 100
        self.assertEqual(zero_days(rows), set())
        with self.assertRaises(ValueError):
            zero_days(rows[:-1])
