import unittest
from collections import Counter

from gallery import rename, intraday, summarize, details, check_pair


def day():
    return [
        dict(tick=str(t), prev="1000", qty="0", last="", bid="", ask="")
        for t in range(1, 256)
    ]


class Intraday(unittest.TestCase):
    def test_gaps_exclude_auctions_and_inactive_ticks(self):
        raw = day()
        raw[9].update(qty="50", last="1002")
        raw[15].update(qty="900", last="997", bid="996", ask="998")
        raw[254].update(qty="30", last="994")
        row = intraday(raw, Counter({10: 33, 16: 100}), 980, 236)
        self.assertEqual(row["prev"], 1000)
        p = row["points"]
        self.assertEqual(len(p), 239)
        self.assertEqual(p[0], [10, 1002, 50, None, None, 33])
        self.assertEqual(p[1], [16, 997, 900, 996, 998, 100])
        self.assertEqual(p[2], [17, None, 0, None, None, 0])
        self.assertEqual(p[-1], [255, 994, 30, None, None, 0])

    def test_empty_day_is_empty(self):
        self.assertFalse(any(r[1] for r in intraday(day(), {}, 0, 237)["points"]))

    def test_corrupt_ticks_or_snapshots(self):
        for bad in ({"tick": "1"}, {"last": "909"}, {"prev": "900"}, {"qty": "300"}):
            raw = day()
            raw[19].update(bad)
            with self.assertRaises(ValueError):
                intraday(raw, {}, 0, 237)
        with self.assertRaises(ValueError):
            intraday(day()[:-1], {}, 0, 237)

    def test_volume_gap_and_trade_overflow(self):
        for fills, qty, gaps in [
            ({255: 1}, 0, 237),
            ({13: 2}, 0, 237),
            ({}, 1, 237),
            ({}, 0, 236),
        ]:
            with self.assertRaises(ValueError):
                intraday(day(), fills, qty, gaps)

    def test_intraday_cannot_use_nontrading_ticks(self):
        raw = day()
        raw[10].update(last="998", qty="100")
        with self.assertRaises(ValueError):
            intraday(raw, {}, 100, 237)

    def test_multiple_orders_auction_and_passive(self):
        orders = [
            "O,1,10,0,A,T,P,100,512,517,9,1,800,10,3",
            "O,1,16,0,S,T,P,200,512,527,16,16,800,21,4",
            "O,1,16,0,S,T,R,60,512,5,16,16,799,21,8",
            "O,1,16,1,S,T,R,30,512,5,16,16,799,21,9",
            "O,1,16,0,N,T,B,100,512",
            "O,1,16,0,S,P,R,80,512,5,16,16,799,21,7",
        ]
        self.assertEqual(details(orders)[1], {10: 100, 16: 260})
        with self.assertRaises(ValueError):
            details([orders[0].replace("517", "512")])


class Summary(unittest.TestCase):
    def test_summary_distinguishes_buy_window_and_inventory(self):
        rows = [Counter(qty=1) for _ in range(40)]
        rows[24].update(bought=1000, touch=1)
        rows[25].update(bought=10, bought_all=30, next_sold=5, end_pnl=-123)
        rows[38].update(bought=20, bought_all=40, next_sold=7, end_pnl=12)
        rows[39].update(bought=90, held=99, missing=101)
        rows[39]["qty"] = 0
        info = summarize(rows)
        self.assertEqual(info["bought"], 30)
        self.assertEqual(info["bought_all"], 70)
        self.assertEqual(info["next_sold"], 12)
        self.assertEqual(info["end_pnl"], -111)
        self.assertEqual(info["held"], 99)
        self.assertEqual(info["missing"], 101)
        self.assertEqual(info["zero"], 1)
        self.assertEqual(info["touch"], 1)
        with self.assertRaises(ValueError):
            summarize(rows[1:])

    def test_day_40_is_not_in_overnight_window(self):
        rows = [Counter(qty=1) for _ in range(40)]
        rows[39].update(bought=1000, held=1000)
        self.assertEqual(summarize(rows)["bought"], 0)

    def test_label_safety(self):
        raw = "R25 · 等待与重评组合 ← R25 总览 R22 统一 R25ABCD"
        page = rename(raw, "learn")
        self.assertIn("R26 学习", page)
        self.assertIn("R27 总览", page)
        self.assertNotIn("R22 统一", page)
        self.assertIn("R25ABCD", page)
        self.assertNotIn("等待与重评组合", page)
        with self.assertRaises(KeyError):
            rename(raw, "unknown")

    def test_linked_day_alignment(self):
        x = [{"qty": 500, "bought_T": 300, "touch": 0, "close": 750} for _ in range(40)]
        points = [[1000, 300, 500, 0, 750] for _ in range(5)]
        check_pair(x, points)
        for i in (1, 2, 3, 4):
            y = [r[:] for r in points]
            y[0][i] += 1
            with self.assertRaises(ValueError):
                check_pair(x, y)


class Overview(unittest.TestCase):
    def setUp(self):
        self.rows = []
        self.refs = []
        for arm in (16, 17, 316, 317):
            values = dict(
                code="all", days=3375, no_trade=3, two=arm, next_sold=100, eligible=200
            )
            self.rows.append(
                dict(
                    **values,
                    scope="all",
                    version="learn" if arm % 2 else "both",
                    price="200" if arm > 300 else "original",
                    events=3240,
                    touch=1,
                    missing_bid=1200,
                    bid60=15,
                    frozen60=12,
                    total_bp=-1.0,
                    sold_pct=50,
                )
            )
            self.refs.append(dict(**values, arm=arm, lower=1))

    def test_sort_order_is_independent_of_source(self):
        from gallery import paired

        rows = paired(self.rows[::-1], self.refs)
        self.assertEqual([r["two"] for r in rows], [16, 17, 316, 317])
        self.assertEqual(rows[0]["next_sold"], 100)
        self.assertEqual(rows[0]["missing_bid"], 1200)

    def test_inconsistent_results_fail(self):
        from gallery import paired

        for field in (
            "touch",
            "days",
            "two",
            "next_sold",
            "events",
            "sold_pct",
            "eligible",
        ):
            wrong = [dict(r) for r in self.rows]
            wrong[0][field] += 1
            with self.assertRaises(ValueError):
                paired(wrong, self.refs)

    def test_duplicate_or_missing_version_fails(self):
        from gallery import paired

        for tail, rules in (
            (self.rows + self.rows[:1], self.refs),
            (self.rows, self.refs[1:]),
            (self.rows[1:], self.refs),
        ):
            with self.assertRaises(ValueError):
                paired(tail, rules)
