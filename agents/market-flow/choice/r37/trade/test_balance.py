"""用最小的逐笔样本核对做 T 实成、个人库存和观察窗口。"""

import unittest

from balance import prior_quiet, measure, rate
from t_queue import Order


def filled(oid, t, buy, qty, owner=501, stock=0):
    x = Order(oid, t, owner, stock, buy, 5000, qty)
    x.fill(t, qty)
    return x


class Balance(unittest.TestCase):
    def test_no_offset_between_accounts_stocks_or_days(self):
        orders = [
            filled(1, 20, True, 500),
            filled(2, 21, False, 100),
            filled(3, 22, False, 100, owner=502),
            filled(4, 22, False, 100, stock=1),
            filled(5, 275, False, 200),
        ]
        n = measure(orders, {})
        self.assertEqual((n["buy"], n["sell"]), (500, 500))
        self.assertEqual((n["daily_abs"], n["period_abs"]), (800, 400))
        self.assertEqual((n["both"], n["only_buy"], n["only_sell"]), (1, 0, 3))
        self.assertEqual((n["net_buy"], n["net_sell"]), (200, 200))

    def test_count_shares_not_submissions(self):
        x = Order(1, 32, 501, 0, True, 5001, 1000, before_bid=4999, before_ask=5005)
        x.fill(33, 100)
        x.fill(255, 200)
        x.close(255, 700)
        y = Order(2, 32, 502, 0, True, 4999, 1000, before_bid=4999, before_ask=5005)
        y.close(255, 1000)
        n = measure([x, y], {(31, 0): (15, True)})
        self.assertEqual((n["buy"], n["only_buy"]), (300, 1))
        self.assertEqual((n["prior"], n["prior_better"], n["prior_later"]), (2, 1, 1))
        self.assertEqual(n["prior_active"], 0)

    def test_prior_window_can_end_with_trade_now(self):
        x = filled(1, 31, False, 100)
        x.before_bid, x.before_ask, x.initial_taker = 5010, 5020, True
        y = filled(2, 31, True, 100)
        z = Order(3, 31, 501, 0, False, 5050, 100)
        z.fill(255, 100)
        n = measure([x, y, z], {(30, 0): (15, True), (31, 0): (0, False)})
        self.assertEqual((n["prior"], n["prior_cross"], n["prior_active"]), (3, 1, 1))
        self.assertEqual((n["prior_passive"], n["prior_close"]), (1, 1))
        self.assertEqual(n["prior_better"], 0)

    def test_breaks_and_bad_data(self):
        self.assertFalse(prior_quiet(16, 0, {(15, 0): (15, True)}))
        self.assertFalse(prior_quiet(136, 0, {(135, 0): (15, True)}))
        self.assertFalse(prior_quiet(33, 0, {(32, 0): (14, True)}))
        self.assertTrue(prior_quiet(31 + 255, 0, {(30 + 255, 0): (15, True)}))
        with self.assertRaises(ValueError):
            x = filled(1, 31, False, 100)
            x.fills = [(32, -100)]
            measure([x], {})
        self.assertEqual(rate(0, 0), "")
        self.assertEqual(rate(1, 3), 33.3333)

    def test_rejected_order_does_not_improve_book(self):
        x = Order(1, 32, 501, 0, True, 5001, 1000, before_bid=4999, before_ask=5005)
        x.close(32, 1000)
        x.reason = "Aborted"
        n = measure([x], {(31, 0): (15, True)})
        self.assertEqual((n["prior"], n["prior_better"]), (1, 0))

    def test_first_print_all_vs_quiet_only(self):
        active = filled(1, 30, False, 100)
        active.before_bid = 5000
        active.initial_taker = True
        passive = filled(2, 32, False, 100)
        late = Order(3, 34, 502, 0, True, 5000, 150)
        late.fill(35, 50)
        late.fill(255, 100)
        auction = Order(4, 34, 503, 0, True, 5000, 100)
        auction.fill(255, 100)
        n = measure(
            [active, passive, late, auction], {(31, 0): (15, True), (33, 0): (0, False)}
        )
        self.assertEqual(
            (n["active"], n["passive"], n["later"], n["close"]), (1, 1, 1, 1)
        )
        self.assertEqual(
            (n["prior_active"], n["prior_passive"], n["prior_later"], n["prior_close"]),
            (0, 1, 0, 0),
        )

    def test_intended_improvement_is_not_always_better_on_arrival(self):
        x = Order(1, 32, 501, 0, True, 5001, 1000, before_bid=5002, before_ask=5005)
        x.fill(35, 1000)
        y = Order(2, 32, 502, 0, True, 5002, 1000, before_bid=5001, before_ask=5005)
        y.close(255, 1000)
        n = measure([x, y], {(31, 0): (15, True)}, {(32, 0, 501, True)})
        self.assertEqual(
            (n["prior_changed"], n["prior_changed_better"], n["prior_changed_filled"]),
            (1, 0, 1),
        )
        self.assertEqual(n["prior_better"], 1)
