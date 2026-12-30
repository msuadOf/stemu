"""锁定逐笔成交价格、无量口径和双价刻度。"""

import unittest
from gallery import frame, join, nearest, html


def points():
    return [[t, None, None, 0, None, None, 0, 0] for t in [10, *range(16, 253), 255]]


def sample():
    p = points()
    p[0] = [10, 19990, 19990, 100, None, None, 0, 0]
    p[1] = [16, 20000, 20000, 200, 19999, 20000, 100, 100]
    p[2] = [17, 20000, 20000, 100, 20000, 20001, 0, 100]
    for row in p[3:]:
        row[1] = 20000
    return dict(
        prev=20000, date="2030-01-02", zero=235, two=1, qty=400, pts=p, close=20000
    )


TRADES = [
    "O,1,10,4,A,P,R,100,512,7,1,8,19990,1,2",
    "O,1,16,4,B,R,P,100,45,506,16,12,20010,3,4",
    "O,1,16,4,S,T,H,100,512,526,11,16,20000,6,7",
    "O,1,17,4,S,T,R,100,510,24,14,17,20000,8,9",
]


class Gallery(unittest.TestCase):
    def test_distribution(self):
        self.assertEqual(nearest(list(range(10))), 8)
        self.assertEqual(nearest([1, 7]), 7)
        self.assertIsNone(nearest([]))

    def test_dual(self):
        r = frame(sample(), TRADES, 1, 4)
        self.assertEqual((r["active"], r["p90"], r["daily"]), (2, 5, 10))
        self.assertEqual(r["legs"][0][0], ["A", 512, "P", 7, "R", 100, 19990])
        self.assertEqual(r["legs"][1][1], ["S", 512, "T", 526, "H", 100, 20000])
        self.assertEqual(r["legs"][3], [])

    def test_zero(self):
        chart = dict(
            prev=1000,
            date="2030-01-02",
            zero=237,
            two=0,
            qty=0,
            pts=points(),
            close=1000,
        )
        r = frame(chart, [], 1, 4)
        self.assertEqual(r["active"], 0)
        self.assertIsNone(r["p90"])
        self.assertIsNone(r["daily"])

    def test_mismatch(self):
        with self.assertRaises(ValueError):
            frame(sample(), TRADES[:-1], 1, 4)
        with self.assertRaises(ValueError):
            frame(sample(), [x.replace("17,20000", "17,19999") for x in TRADES], 1, 4)
        with self.assertRaises(ValueError):
            frame(dict(sample(), zero=234), TRADES, 1, 4)
        with self.assertRaises(ValueError):
            frame(dict(sample(), qty=300), TRADES, 1, 4)

    def test_pair(self):
        row = frame(sample(), TRADES, 1, 4)
        join([row] * 4, 1)
        for k, v in (("date", "2030-01-03"), ("prev", 30000)):
            with self.assertRaises(ValueError):
                join([row] * 3 + [dict(row, **{k: v})], 1)
        join([row] * 3 + [dict(row, prev=30000)], 2)

    def test_fifth(self):
        row = frame(sample(), TRADES, 1, 4)
        join([row] * 5, 1, 5)
        with self.assertRaises(ValueError):
            join([row] * 4, 1, 5)

    def test_size(self):
        with self.assertRaises(ValueError):
            html(["大" * 340000])

    def test_reference(self):
        from gallery import reconcile

        pair = frame(sample(), TRADES, 1, 4)
        daily = dict(
            prev="20000",
            minutes="237",
            zero="235",
            minute_n="2",
            two="1",
            day_p50="10.0",
            minute_p90="5.0",
        )
        reconcile(pair, daily)
        for field in daily:
            with self.assertRaises(ValueError):
                reconcile(pair, dict(daily, **{field: "-1"}))
        with self.assertRaises(ValueError):
            reconcile(pair, dict(daily, day_p50=""))
