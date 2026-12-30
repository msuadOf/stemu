"""用受理和成交反查等待经验的证据边界。"""

import unittest

from learning import reconcile, describe

S = "Y,S,16,2,502,1,Growth,0,2500,7750,9000"
N = "O,1,16,2,N,P,B,300,502"
F = "O,1,16,2,B,P,R,100,502,88,16,10,520,123,55"
D = "O,1,22,2,S,P,R,150,502,89,16,22,517,123,77"
L = "Y,L,24,2,502,1,16,200,50,1,3750"
R = "Y,S,25,2,502,1,Growth,1,3750,7750,9625"
DATA = [S, N, F, D, L]


def check(lines):
    return reconcile(lines, {502: "Growth", 512: "Growth"})


class History(unittest.TestCase):
    def test_later_fills_only(self):
        rows = check([S, N, F, L, D, R])
        stats = describe(rows)
        self.assertEqual(
            [
                stats[k]
                for k in (
                    "submitted",
                    "accepted",
                    "learned",
                    "used",
                    "queued",
                    "delayed",
                )
            ],
            [2, 1, 1, 1, 200, 150],
        )
        self.assertEqual(stats["wait_p95"], 9625)

    def test_no_accepted_order_no_feedback(self):
        self.assertEqual(describe(check([S]))["learned"], 0)
        with self.assertRaises(ValueError):
            check([S, L])

    def test_sell_and_auction(self):
        rows = check(
            [
                S.replace("502,1", "502,0"),
                N.replace(",B,", ",S,"),
                "O,1,255,2,A,T,P,300,522,502,244,16,517,121,122",
                "Y,L,255,2,502,0,16,300,0,1,4375",
            ]
        )
        self.assertEqual(describe(rows)["delayed"], 300)

    def test_cross_day_keeps_and_resets(self):
        keep = R.replace(",25,", ",271,")
        reset = S.replace(",16,", ",271,")
        self.assertEqual(describe(check([*DATA, keep]))["carried"], 1)
        self.assertEqual(describe(check([*DATA, reset]))["reset"], 1)
        with self.assertRaises(ValueError):
            check([*DATA, reset.replace("271", "27")])

    def test_zero_fill_and_integer_division(self):
        rows = check(
            [
                S,
                N,
                "Y,L,24,2,502,1,16,300,300,1,1875",
                "Y,S,25,2,502,1,Growth,1,1875,7750,8687",
            ]
        )
        self.assertEqual(describe(rows)["empty"], 1)

    def test_independent_keys_and_peers(self):
        stats = describe(
            check(
                [
                    *DATA,
                    R,
                    S.replace(",16,", ",25,").replace("502", "512"),
                    S.replace(",16,", ",25,").replace("502,1", "502,0"),
                ]
            )
        )
        self.assertEqual((stats["peers"], stats["diverged"]), (1, 1))
        with self.assertRaises(ValueError):
            check([*DATA, R.replace("502", "512")])

    def test_inconsistent_learning_or_ledger(self):
        for invalid in (
            L.replace("3750", "3751"),
            L.replace("200,50", "201,51"),
            L.replace("24", "20"),
            L.replace("24", "16"),
            L.replace("200,50", "200,0"),
        ):
            with self.subTest(invalid), self.assertRaises(ValueError):
                check([S, N, F, D, invalid])
        for lines in (
            [S, N, N],
            [S, N, F, D, L, L],
            [S, S],
            [N],
            [S, N, D, D, D],
            [S.replace("9000", "9001")],
            [S.replace("Growth", "Balanced")],
            [S, N, F, D.replace(",123,", ",124,")],
            [S, N, F, D.replace(",89,", ",502,")],
        ):
            with self.subTest(lines), self.assertRaises(ValueError):
                check(lines)

    def test_unlearned_quantity_is_disclosed(self):
        stats = describe(check([S, N, F, D]))
        self.assertEqual(
            (stats["unobserved_delayed"], stats["learned"], stats["rested"]),
            (150, 0, 1),
        )

    def test_no_incomplete_run(self):
        from learning import complete_log

        tail = [
            f"A,2030-01-{d:02},{code},0,0,237,0,0"
            for d in range(1, 26)
            for code in ("000812", "002156", "300260", "600101", "600610")
        ]
        self.assertEqual(list(complete_log([*DATA, *tail])), DATA)
        for rows in (tail[:-1], [*tail, tail[-1]]):
            with self.assertRaises(ValueError):
                list(complete_log(rows))

    def test_triple_peer_witness_is_order_independent(self):
        from learning import collect

        lines = [
            *DATA,
            R,
            S.replace(",16,", ",25,").replace("502", "512"),
            S.replace(",16,", ",25,").replace("502", "517"),
        ]
        c, _, peer = collect(reconcile(lines, {a: "Growth" for a in [502, 512, 517]}))
        self.assertEqual(
            (c["peers"], c["diverged"], peer["low_owner"], peer["high_owner"]),
            (1, 1, 512, 502),
        )
