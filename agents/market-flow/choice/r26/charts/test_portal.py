import unittest
from collections import Counter
from portal import inventory, landing, rename, timeline, LABELS, DAYS


def samples():
    return {
        key: [
            [[100, 50, 200, 0, 1300 + i], [100, 60, 220, 100, 1290 + i]] for _ in DAYS
        ]
        for i, key in enumerate(LABELS)
    }


def charts():
    return {
        (key, side): [[(0, 0, False), (1, -70, True)] for _ in DAYS]
        for key in LABELS
        for side in [0, 1]
    }


class Labels(unittest.TestCase):
    def test_different_baselines_and_encoded_payload(self):
        text = "R25 · 等待与重评组合 <a>← R25 总览</a> R22 统一 zR25dR22d"
        self.assertIn("main", rename(text, "bug"))
        self.assertIn("R25 组合", rename(text, "learn"))
        self.assertIn("zR25dR22d", rename(text, "learn"))
        self.assertNotIn("R22 统一", rename(text, "learn"))

    def test_both_views_have_independent_five_days(self):
        body = landing(samples(), charts())
        self.assertEqual(body.count("seed=2001"), 20)
        self.assertEqual(body.count("bug/index.html?"), 10)
        self.assertEqual(body.count("learn/index.html?"), 10)
        self.assertEqual(body.count("13.01"), 5)
        self.assertIn("第 25 日", body)
        self.assertIn("R25 组合", body)
        self.assertIn("main", body)

    def test_reject_missing(self):
        groups = samples()
        groups["learn"].pop()
        with self.assertRaises(ValueError):
            landing(groups, charts())

    def test_zero_volume(self):
        groups = samples()
        data = charts()
        groups["bug"][1][1] = [0, 0, 0, 0, 1368]
        data["bug", 1][1] = []
        self.assertIn("无成交", landing(groups, data))

    def test_bundle_has_distinct_names(self):
        self.assertEqual(len(set(sum(LABELS.values(), ()))), 4)


class Holding(unittest.TestCase):
    def test_first_row_is_day_end(self):
        days = [Counter(buy=100, T=100, sell=300), Counter(buy=200, T=100, sell=100)]
        rows = inventory(500, days)
        self.assertEqual([r["held"] for r in rows], [500, 600])
        self.assertEqual([r["sold"] for r in rows], [300, 100])
        self.assertEqual([r["bought"] for r in rows], [100, 200])

    def test_impossible_first_day(self):
        with self.assertRaises(ValueError):
            inventory(100, [Counter(buy=200)])

    def test_today_buy_is_not_sellable(self):
        with self.assertRaises(ValueError):
            inventory(400, [Counter(), Counter(buy=100, sell=410)])

    def test_timeline_contains_each_day(self):
        rows = [
            dict(
                held=2000,
                bought=100,
                sold=100,
                T=100,
                total=100,
                close=1230 + i,
                touch=0,
                qty=100,
            )
            for i in range(40)
        ]
        body = timeline([rows, rows])
        self.assertEqual(body.count("<button"), 40)
        self.assertIn("12.69", body)
        self.assertIn("2,000", body)
        with self.assertRaises(ValueError):
            timeline([rows[:-1], rows])
