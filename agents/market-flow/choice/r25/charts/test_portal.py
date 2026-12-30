"""R25 离线图廊的买腿、交易日和版本边界。"""

import unittest

from portal import decorate, match, prepare


def trade(role="B", who=501, start=17, q=100, day=21):
    return f"O,{day},17,0,{role},T,P,{q},501,{who},{start},16,956,5,6"


BID = "O,21,17,0,N,T,B,500,501"
ASK = "O,21,17,0,N,T,S,200,501"


class PortalTests(unittest.TestCase):
    def test_market_and_buy_are_different(self):
        rows = [BID, ASK, trade(), trade("S", 505), trade("A", 505)]
        self.assertEqual(match(rows)[21, "000812"], [500, 200, 300])

    def test_shortage_duplicate_and_cross_day(self):
        for rows in [[BID, trade(q=501)], [BID, BID], [BID, trade(day=22)]]:
            with self.assertRaises(ValueError):
                match(rows)

    def test_serial_change_and_wrong_clock(self):
        for bad in [trade().replace(",5,6", ",7,6"), trade(start=18)]:
            with self.assertRaises(ValueError):
                match([BID, trade(), bad])

    def test_no_trade_and_no_touch(self):
        rows = [dict(day=21, code="000812", qty=0, lower_qty=0, close=123)]
        self.assertEqual(prepare(rows, {}), {"21/000812": [0, 0, 0, 0, 123]})
        with self.assertRaises(ValueError):
            prepare(rows, {(21, "000812"): [0, 0, 200]})
        with self.assertRaises(ValueError):
            prepare(rows, {(23, "000812"): [0, 0, 0]})

    def test_safe_variant_label(self):
        from r24.charts import gallery

        html = gallery.render(
            gallery.TEMPLATE.read_text().replace("<!--DATA-->", "GZR24abc"), {}
        )
        final = decorate(html, "decay", {})
        self.assertIn("仅参考价重评相对R22 统一", final)
        self.assertIn("GZR24abc", final)
        self.assertNotIn("R24 候选", final)
        self.assertIn("做 T 买入", final)
        with self.assertRaises(ValueError):
            decorate("缺失入口", "both", {})


class HomepageTests(unittest.TestCase):
    def test_three_pairs_have_consistent_baseline(self):
        from portal import NAMES, landing

        days = {
            name: [[[0, 0, 0, 0, 4400], [500, 100, 200, 0, 4400]] for _ in range(5)]
            for name in NAMES
        }
        dots = {key: [[] for _ in range(5)] for key in ("uniform", *NAMES)}
        html = landing(days, dots)
        self.assertEqual(html.count("code=000812"), 20)
        self.assertIn("44.00", html)
        self.assertIn("无成交", html)
        for variant in NAMES:
            self.assertIn(f"{variant}/index.html?price=200", html)
        days["both"][0][0][-1] = 4401
        with self.assertRaises(ValueError):
            landing(days, dots)

    def test_incomplete_days(self):
        from portal import NAMES, landing

        with self.assertRaises(ValueError):
            landing({name: [] for name in NAMES}, {})


class MinuteDots(unittest.TestCase):
    def setUp(self):
        self.r = dict(
            close=1010,
            prev=1000,
            qty=500,
            pts=[
                [10, None, None, 0],
                [16, 1000, None, 200],
                [17, 1000, None, 0],
                [18, 1010, None, 300],
            ],
        )
        self.row = [500, 100, 500, 0, 1010]

    def test_only_actual_activity_and_t0_highlight(self):
        from portal import points, spark

        drawn = points(self.r, {18: 100}, self.row)
        self.assertEqual(drawn, [(1, 0, False), (3, 100, True)])
        svg = spark(drawn, -200, 200)
        self.assertEqual(svg.count("<circle"), 2)
        self.assertEqual(svg.count('class="t0"'), 1)
        self.assertNotIn("<circle", spark([], -200, 200))

    def test_unknown_or_unfilled_trade_is_not_drawn(self):
        from portal import points

        for buys in [{17: 100}, {19: 100}, {18: 99}]:
            with self.assertRaises(ValueError):
                points(self.r, buys, self.row)


class TimelineTests(unittest.TestCase):
    def rows(self):
        from portal import NAMES

        return [
            dict(
                mode=key,
                day=d,
                owner=o,
                close=4300,
                volume=1400,
                touch=int(d == 23),
                raw=4,
                blocked=4 if key in ("uniform", "pace") else 2,
                accepted=1000 if d > 32 else 0,
                filled=100 if d > 33 else 0,
            )
            for key in ("uniform", *NAMES)
            for d in range(1, 41)
            for o in (0, 512)
        ]

    def test_real_pause_and_owner_volume(self):
        from portal import timeline

        panel = timeline(self.rows())
        self.assertEqual(panel.count("<button "), 80)
        self.assertIn("80 / 80", panel)
        self.assertIn("40 / 80", panel)
        self.assertEqual(panel.count('data-day="40"'), 4)

    def test_missing_account_and_mismatched_sales(self):
        from portal import timeline

        rows = self.rows()
        for bad in [
            rows[:-1],
            rows + [rows[-1]],
            rows[:-1] + [dict(rows[-1], filled=1100)],
            rows[:-1] + [dict(rows[-1], blocked=5)],
        ]:
            with self.assertRaises(ValueError):
                timeline(bad)

    def test_no_touch_without_exchange_trade(self):
        from portal import timeline

        rows = self.rows()
        for r in rows:
            if r["day"] == 23:
                r["volume"] = 0
        with self.assertRaises(ValueError):
            timeline(rows)
