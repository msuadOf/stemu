"""核对逐拍成交腿、集合阶段和逐股聚合。"""

import unittest
from collections import Counter
from recount import decode, verify_prints, pool, check, choice


class Report(unittest.TestCase):
    def test_decode(self):
        d, i, point = decode("O,1,16,0,B,T,P,100,515,512,16,1,7433,37,2")
        self.assertEqual(
            (d, i, point),
            (1, 0, (16, "B", "T", "P", 100, 515, 512, 16, 1, 7433, 37, 2)),
        )

    def test_invalid(self):
        for line in (
            "O,1,16,5,B,T,P,100,515,512,16,1,7433,37,2",
            "O,1,16,0,N,T,S,1,27",
            "O,26,16,0,S,T,P,100,515,512,16,1,7433,37,2",
        ):
            with self.subTest(line=line), self.assertRaises(ValueError):
                decode(line)

    def test_prints(self):
        row = [
            (16, "B", "T", "P", 100, 515, 512, 16, 1, 7433, 37, 2),
            (16, "S", "T", "T", 100, 515, 515, 16, 16, 7433, 37, 3),
        ]
        verify_prints(row, (7433, 200, 1486600, 100, 100, 0))
        with self.assertRaises(ValueError):
            verify_prints(row, (7433, 200, 1486600, 0, 100, 100))
        with self.assertRaises(ValueError):
            verify_prints(row, (7433, 200, 1, 100, 100, 0))

    def test_empty_prints(self):
        verify_prints([], (0, 0, 0, 0, 0, 0))
        with self.assertRaises(ValueError):
            verify_prints([], (1, 0, 0, 0, 0, 0))

    def test_pool(self):
        rows = [
            Counter(two=3, levels_max=7, spread_max_bp=3.2),
            Counter(two=5, levels_max=5, spread_max_bp=8.6),
        ]
        group = pool(rows)
        self.assertEqual(
            (group["two"], group["levels_max"], group["spread_max_bp"]), (8, 7, 8.6)
        )

    def test_empty_pool(self):
        with self.assertRaises(ValueError):
            pool([])

    def test_check(self):
        check({"a": 12, "b": 0}, {"a": "12", "b": "0"}, ["a", "b"])
        with self.assertRaises(ValueError):
            check({"a": 12, "b": 0}, {"a": "12", "b": "1"}, ["a", "b"])

    def test_censored(self):
        self.assertEqual(choice(2, 0), None)
        self.assertEqual(choice(4, 8), 50)


class Matched(unittest.TestCase):
    def test_aligned(self):
        from recount import matched

        before = {
            ("x", "1"): Counter(no_trade=1),
            ("y", "2"): Counter(no_trade=1),
            ("z", "3"): Counter(no_trade=0),
        }
        after = {
            ("y", "2"): Counter(no_trade=0),
            ("z", "3"): Counter(no_trade=1),
            ("x", "1"): Counter(no_trade=1),
        }
        self.assertEqual(
            matched(before, after, "no_trade"), dict(added=1, cleared=1, kept=1)
        )
        self.assertEqual(
            matched(before, after, "no_trade", "z"), dict(added=1, cleared=0, kept=0)
        )
        with self.assertRaises(ValueError):
            matched(before, {}, "no_trade")

    def test_price_hit(self):
        from recount import maximal

        source = {
            ("x", "a"): Counter(spread_max_bp=345.5),
            ("x", "b"): Counter(spread_max_bp=10),
            ("y", "a"): Counter(spread_max_bp=400),
        }
        self.assertEqual(maximal(source, "spread_max_bp"), ("y", "a", 400))
        self.assertEqual(maximal(source, "spread_max_bp", "x"), ("x", "a", 345.5))

    def test_empty_maximal(self):
        from recount import maximal

        source = {("x", "a"): Counter()}
        self.assertEqual(maximal(source, "spread_max_bp"), (None, None, None))
