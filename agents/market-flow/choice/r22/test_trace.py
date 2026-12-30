"""机构执行意图与受理、实成的对应关系。"""

import unittest

from trace_memory import reconcile, summarize

C = "X,C,272,0,525,6,1,800,600,3,297,298,298,500,1250"
A = "X,A,273,0,525,6,1,299,400"
N = "O,2,18,0,N,P,B,400,525"
F = "O,2,18,0,B,P,R,100,525,1,18,11,298,1251,2014"
P = "O,2,19,0,S,P,R,200,525,2,18,19,299,1251,2015"


class TestTrace(unittest.TestCase):
    def test_count_actual_legs(self):
        rows = reconcile([C, A, N, F, P], {(2, 18, 0, "B"): {525, 502}})
        stats = summarize(rows)
        self.assertEqual(
            (
                stats["partial"],
                stats["accepted"],
                stats["active_qty"],
                stats["other_qty"],
                stats["sync_chase_ticks"],
            ),
            (1, 1, 100, 200, 1),
        )

    def test_no_inferred_rejection(self):
        self.assertEqual(summarize(reconcile([C], {}))["unpaired"], 1)
        stats = summarize(reconcile([C, A], {}))
        self.assertEqual((stats["attempt"], stats["accepted"]), (1, 0))

    def test_wait_is_not_capped_retry(self):
        w = A.replace(",A,", ",W,").replace("299,400", "296,900")
        stats = summarize(reconcile([C, w, N.replace("400", "900")], {}))
        self.assertEqual((stats["wait"], stats["attempt"]), (1, 0))

    def test_identity_time_and_limits(self):
        for invalid in (
            A.replace("273", "272"),
            A.replace("273", "530"),
            A.replace(",6,", ",8,"),
            A.replace("400", "700"),
            A.replace("400", "50"),
            A.replace("299", "300"),
        ):
            with self.subTest(invalid), self.assertRaises(ValueError):
                reconcile([C, invalid], {})

    def test_bad_receipt_or_fill(self):
        for tail in (
            [N, N],
            [N.replace("400", "300")],
            [F],
            [N, F.replace("100", "500")],
        ):
            with self.subTest(tail), self.assertRaises(ValueError):
                reconcile([C, A, *tail], {})

    def test_sell(self):
        c = "X,C,19,1,512,1,0,16700,15600,3,2706,2705,2705,1400,4294967302"
        a = "X,A,22,1,512,1,0,2705,3900"
        n = "O,1,22,1,N,P,S,3900,512"
        f = "O,1,22,1,S,P,P,3900,505,512,18,22,2705,4294967332,4294967351"
        self.assertEqual(summarize(reconcile([c, a, n, f], {}))["active_qty"], 3900)

    def test_paid_retries_never_quote_a_limit(self):
        from trace_memory import check_limits

        rows = reconcile([C, A, N, F, P], {})
        check_limits(rows, {(2, 0): (257, 314)})
        for prices in [(257, 299), (299, 314)]:
            with self.assertRaises(ValueError):
                check_limits(rows, {(2, 0): prices})

    def test_first_touch_uses_trade_not_submission(self):
        from trace_memory import first_touch

        lines = [C, A, N, F, P]
        r = first_touch(lines, {(2, 0): (299, 200)})
        self.assertEqual((r[0]["tick"], r[0]["active"], r[0]["earlier"]), (19, "S", 1))
        with self.assertRaises(ValueError):
            first_touch(lines, {(2, 0): (299, 201)})
