"""静默分母、送达和首成归因的短测。"""

import unittest

from liquidity import bucket, classify, reconcile
from t_queue import Order


class TestTrace(unittest.TestCase):
    def test_spread(self):
        for ask, bid, name in [
            (0, 500, "missing"),
            (100001, 100000, "<1"),
            (20001, 19999, "1-3"),
            (20003, 19997, "1-3"),
            (20004, 19996, ">3-10"),
            (20010, 19990, "10-<100"),
            (20100, 19900, ">=100"),
        ]:
            self.assertEqual(bucket(bid, ask), name)
        with self.assertRaises(ValueError):
            bucket(1001, 1000)

    def test_order(self):
        old = Order(1, 16, 501, 0, True, 10000, 200)
        old.fill(31, 200)
        now = Order(2, 31, 501, 0, True, 10001, 200, before_bid=10000, before_ask=10002)
        now.fill(31, 200)
        row = classify(now, 0, [old])
        self.assertEqual(
            (row["better"], row["prior15"], row["filled"], row["active"]), (1, 1, 1, 0)
        )
        now.reason = "Aborted"
        now.fills.clear()
        self.assertEqual(classify(now, 1, [old])["better"], 0)
        now.before_ask = 10001
        row = classify(now, 1, [old])
        self.assertEqual(
            (row["one_tick"], row["cross"], row["active"], row["sample"]), (1, 1, 0, 1)
        )

    def test_reconcile(self):
        now = Order(
            2, 31, 501, 0, False, 10001, 200, before_bid=10000, before_ask=10002
        )
        log = ["TO34,31,0,501,ask,10001,200,0\n", "TO34,31,0,501,bid,9999,200,0\n"]
        groups, dropped = reconcile(
            [now], log, {(30, 0): (15, True)}, {(30, 0): (10000, 10002)}
        )
        self.assertEqual(dropped, 1)
        self.assertEqual(groups["1-3", "ask"]["better"], 1)
        for bad in [log[:1] * 2, log[1:], [log[0].replace("200", "300")]]:
            with self.assertRaises(ValueError):
                reconcile([now], bad, {(30, 0): (15, True)}, {(30, 0): (10000, 10002)})
        now.t = 136
        groups, _ = reconcile([now], [log[0].replace("31,", "136,")], {}, {})
        self.assertFalse(groups)

    def test_compare_previous_book(self):
        order = Order(
            2, 31, 501, 0, False, 10001, 200, before_bid=10000, before_ask=10002
        )
        log = ["TO34,31,0,501,ask,10001,200,0\n"]
        groups, _ = reconcile(
            [order], log, {(30, 0): (15, True)}, {(30, 0): (10000, 10001)}
        )
        row = groups["1-3", "ask"]
        self.assertEqual(
            (row["changed_book"], row["prev_better"], row["better"]), (1, 0, 1)
        )
        self.assertEqual((row["prev_1_3"], row["prev_one_tick"]), (0, 1))
