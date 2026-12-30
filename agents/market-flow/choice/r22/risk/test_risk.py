"""R22 风险统计。先固定可直接核实的成交事实，再核对单边方向与同步。"""

import unittest
from risk import Order, direction, observe, orders, repeated, tails, verify_day


def point(tick, price, qty=100, buy=0, sell=0):
    return [tick, price, None, qty, None, None, buy, sell]


def ticket(tick, owner=501, price=105, qty=100, plan=3, side="B"):
    o = Order(1, tick, 0, owner, side, qty, plan)
    o.active.append((price, qty))
    o.filled = qty
    return o


class PriceRisk(unittest.TestCase):
    def test_tail_of_absolute_values_excludes_no_trade(self):
        r = tails([-2000, -300, -100, 100, None])
        self.assertEqual(
            (r["abs_p95_bp"], r["p05_bp"], r["p95_bp"], r["no_trade"]),
            (2000, -2000, 100, 1),
        )
        self.assertIsNone(tails([None])["abs_p95_bp"])
        self.assertEqual(tails(list(range(1, 21)))["abs_p95_bp"], 19)

    def test_fills_must_match_minutes_auction_close_and_limit_qty(self):
        chart = dict(
            prev=100,
            close=110,
            qty=500,
            pts=[point(16, 105, 200, 200), point(255, 110, 300)],
        )
        bar = dict(upper=110, lower=90, upper_qty=300, lower_qty=0, high=110, low=105)
        fills = {16: [(105, 200, "B")], 255: [(110, 300, "A")]}
        self.assertEqual(verify_day(chart, bar, fills), 1000)
        with self.assertRaises(ValueError):
            verify_day(chart, dict(bar, upper_qty=0), fills)
        with self.assertRaises(ValueError):
            verify_day(chart, bar, {**fills, 16: [(105, 200, "S")]})
        with self.assertRaises(ValueError):
            verify_day(chart, bar, {**fills, 16: [(104, 200, "B")]})

    def test_no_trade_is_not_a_zero_return_trade(self):
        bar = dict(upper=110, lower=90, upper_qty=0, lower_qty=0, high=100, low=100)
        self.assertIsNone(
            verify_day(
                dict(prev=100, close=100, qty=0, pts=[point(10, None, 0)]), bar, {}
            )
        )


class PathRisk(unittest.TestCase):
    def test_trend_uses_only_traded_endpoints_and_resets_at_lunch(self):
        pts = {t: point(t, 100 + t) for t in range(16, 152)}
        self.assertEqual(direction(pts, 22), "B")
        self.assertIsNone(direction(pts, 21))
        self.assertIsNone(direction(pts, 141))
        self.assertEqual(direction(pts, 142), "B")
        pts[18] = point(18, 101)
        self.assertIsNone(direction(pts, 22))
        pts[18] = point(18, 118)
        pts[21] = point(21, 121, 0)
        self.assertIsNone(direction(pts, 22))
        pts = {t: point(t, 200 - t) for t in range(16, 23)}
        self.assertEqual(direction(pts, 22), "S")

    def test_one_holder_split_fill_is_not_synchrony_or_wholly_chasing(self):
        points = [point(t, 99 + t - 16) for t in range(16, 23)]
        a = ticket(22)
        a.active = [(104, 70), (105, 30)]
        b = ticket(22, 502, 104)
        c = ticket(22, 503, 106)
        stats, events = observe(points, [a, b])
        self.assertEqual(
            (stats["buy_sync"], stats["buy_chase_sync"], stats["buy_chase_qty"]),
            (1, 0, 30),
        )
        stats, events = observe(points, [a, b, c])
        self.assertEqual((stats["buy_chase_sync"], stats["buy_chase_qty"]), (1, 130))
        self.assertEqual(events[0]["chasing"], 2)
        self.assertEqual(events[0]["chasing_ids"], "501/503")

    def test_repeated_runs_split_days_plans_lunch_and_gaps(self):
        xs = [ticket(t) for t in range(130, 140)]
        xs[-1].plan = 7
        self.assertEqual(repeated(xs), (1, 0))
        xs[3].day = 2
        self.assertEqual(repeated(xs), (0, 0))
        self.assertEqual(
            repeated([ticket(t, qty=200) for t in (20, 21, 22, 23, 24, 26, 27)]), (0, 1)
        )

    def test_order_and_execution_match_plan_and_exclude_self(self):
        lines = [
            "O,1,22,0,N,P,B,100,501",
            "J,22,501,0,8,4,100",
            "O,1,22,0,B,P,T,40,501,501,22,21,110,4,3",
            "K,22,0,4,40,B,110,1",
            "O,1,22,0,B,P,R,60,501,2,22,21,109,4,5",
            "K,22,0,4,60,B,109,0",
        ]
        units, _ = orders(lines, [])
        self.assertEqual(
            (units[0].plan, units[0].active, units[0].filled), (8, [(109, 60)], 100)
        )
        with self.assertRaises(ValueError):
            orders(lines[:-1], [])
        with self.assertRaises(ValueError):
            orders([line.replace("8,4,100", "8,7,100") for line in lines], [])

    def test_missing_plan_link_or_duplicate_submission_is_rejected(self):
        accepted = "O,1,22,0,N,P,B,100,501"
        with self.assertRaisesRegex(ValueError, "J"):
            orders([accepted], [])
        with self.assertRaisesRegex(ValueError, "重复"):
            orders([accepted, accepted], [])

    def test_falling_price_tracks_only_strictly_lower_fills(self):
        points = [point(t, 200 - t) for t in range(16, 23)]
        a = ticket(22, side="S", price=178)
        b = ticket(22, 502, 179, side="S")
        stats, _ = observe(points, [a, b])
        self.assertEqual(
            (
                stats["sell_trend"],
                stats["sell_sync"],
                stats["sell_chase_qty"],
                stats["sell_chase_sync"],
            ),
            (1, 1, 100, 0),
        )

    def test_sell_active_needs_a_unique_real_increment(self):
        lines = ["O,1,22,0,N,P,S,100,501", "O,1,22,0,S,R,P,60,2,501,21,22,109,5,4"]
        plans = ["1,22,0,501,Balanced,5,1,Sell,500,60,440,Active,100"]
        units, _ = orders(lines, plans)
        self.assertEqual((units[0].plan, units[0].active), (5, [(109, 60)]))
        with self.assertRaises(ValueError):
            orders(lines, plans * 2)
        with self.assertRaises(ValueError):
            orders(lines, [])

    def test_renewal_proxy_ignores_completed_and_prior_half(self):
        points = [point(t, 99 + t - 16) for t in range(16, 25)]
        a = ticket(24, price=109)
        prior = ticket(18, price=101)
        prior.active = []
        stats, _ = observe(points, [prior, a])
        self.assertEqual(stats["buy_renew"], 0)
        prior.filled = 20
        stats, _ = observe(points, [prior, a])
        self.assertEqual(stats["buy_renew_chase"], 1)
        prior.tick = 135
        a.tick = 142
        stats, _ = observe([point(t, 99 + t) for t in range(16, 143)], [prior, a])
        self.assertEqual(stats["buy_renew"], 0)


class Summary(unittest.TestCase):
    def test_cross_stock_cv_includes_zero_activity_stock(self):
        from risk import summary

        rows = [
            dict(code="000812", two=0, ret=None, upper=0, lower=0, stats={}),
            dict(
                code="600101",
                two=10,
                ret=200,
                upper=1,
                lower=0,
                stats={"buy_chase": 1, "buy_trend": 5},
            ),
        ]
        both = summary(rows)
        self.assertEqual(
            (both["cv"], both["two"], both["upper"], both["buy_chase_pct"]),
            (1, 10, 1, 20),
        )
        self.assertIsNone(summary(rows[:1])["cv"])
        self.assertIsNone(summary(rows[:1])["buy_chase_pct"])
