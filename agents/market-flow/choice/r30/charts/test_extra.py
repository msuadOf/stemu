"""双价格与历史路径必须用正确的对照，所有时间段均可按单边成交量复算。"""

import unittest
from collections import Counter

from extra import GROUPS, routes, stats, check_row, inject


class ExtraTests(unittest.TestCase):
    def test_matched_control(self):
        for k in ("trend", "permute", "cross", "edge"):
            self.assertEqual(routes("matched-" + k, "original"), ("main", k))
            self.assertEqual(routes("matched-" + k, "200"), ("value", "matched-" + k))
        for k in ("edge", "ask"):
            self.assertEqual(routes(k, "original"), ("main", k))
            self.assertEqual(routes(k, "200"), ("main", k))
        for k, p in [("value", "200"), ("matched-foo", "original"), ("ask", "300")]:
            with self.assertRaises(ValueError):
                routes(k, p)

    def test_reuse(self):
        result = Counter(
            (p, v) for g in GROUPS for p in ("original", "200") for v in routes(g, p)
        )
        self.assertEqual(len(result), 14)
        self.assertEqual(result["original", "edge"], 2)
        self.assertEqual(result["200", "main"], 2)
        self.assertEqual(result["200", "value"], 4)

    def test_auction_and_continuous(self):
        pts = (
            [[10, 1000, 1000, 200, None, None, 0, 0]]
            + [[t, 1000, 1000, 0, 999, 1000, 0, 0] for t in range(16, 253)]
            + [[255, 999, 999.6, 300, None, None, 0, 0]]
        )
        data = dict(
            pts=pts, qty=500, prev=990, close=999, two=0, zero=237, buy=0, sell=0
        )
        r = stats(data, 200)
        self.assertEqual(
            (r["qty"], r["one"], r["two"], r["lower"], r["no_trade"]),
            (500, 237, 0, 1, 0),
        )
        check_row({k: str(v) for k, v in r.items()}, r)
        for bad in [
            dict(qty=499),
            dict(pts=pts[1:]),
            dict(pts=[*pts[:-1], pts[0]]),
            dict(two=1),
        ]:
            with self.assertRaises(ValueError):
                stats(data | bad, 200)
        with self.assertRaises(ValueError):
            check_row({k: str(v) for k, v in r.items()} | {"two": "1"}, r)

    def test_zero(self):
        pts = [[t, None, None, 0, None, None, 0, 0] for t in [10, *range(16, 253), 255]]
        data = dict(
            pts=pts, qty=0, prev=1000, close=1000, two=0, zero=237, buy=0, sell=0
        )
        r = stats(data, 0)
        self.assertEqual(
            (r["qty"], r["one"], r["two"], r["no_trade"], r["frozen60"]),
            (0, 0, 0, 1, 1),
        )
        with self.assertRaises(ValueError):
            stats(data, 100)

    def test_entry(self):
        page = '<header><div class="status">Real</div></header>'
        link = inject(page)
        self.assertIn('href="extra/index.html"', link)
        self.assertIn("Real", link)
        with self.assertRaises(ValueError):
            inject(link)
        with self.assertRaises(ValueError):
            inject(page + page)
