"""约束同种子配对、复审前后量和真实分钟口径。"""

import unittest

from gallery import FIXED, compare, pack, snapshots, pulse, pick


class ChartTests(unittest.TestCase):
    def test_minute_checks_volume_and_clock(self):
        rows = [(t, None, 0, 0, None, None, 0, 0, 0) for t in range(1, 256)]
        rows[16] = (17, 755, 100, 75500, 754, 756, 0, 100, 0)
        rows[135] = (136, 759, 100, 75900, 758, 760, 0, 0, 100)
        bar = dict(
            prev=755, upper=831, lower=680, close=759, low=755, high=759, qty=200
        )
        chart = pack(rows, bar)
        self.assertEqual(len(chart["pts"]), 239)
        self.assertEqual(chart["pts"][1][1:4], [None, None, 0])
        self.assertEqual(chart["pts"][3][1:4], [755, 755, 0])
        self.assertEqual(chart["pts"][121][1:4], [759, 757, 100])
        with self.assertRaises(ValueError):
            pack(rows, dict(bar, qty=300))
        with self.assertRaises(ValueError):
            pack(rows[::-1], bar)

    def test_compare_and_select_both_directions(self):
        a = dict(
            close=755,
            date="2030-01-02",
            prev=755,
            zero=82,
            flat=10,
            two=9,
            cross=4,
            peak5=1200,
            silent=4,
            qty=5000,
        )
        b = dict(a, flat=30)
        k = (7, 1, "600101")
        labels = pick(compare({FIXED: a, k: b}, {FIXED: b, k: a}))
        self.assertEqual(next(iter(labels)), FIXED)
        self.assertIn("同价缩短最多", labels[k])
        self.assertIn("同价延长最多", labels[FIXED])
        for invalid in (
            {},
            {FIXED: dict(a, date="2030-01-03")},
            {FIXED: dict(a, prev=20000)},
        ):
            with self.assertRaises(ValueError):
                compare({FIXED: a}, invalid)

    def test_snapshots_keep_unchanged_minutes_and_new_plan(self):
        rows = [
            "day,tick,stock,owner,style,plan,version,side,target,filled,remaining,status,held",
            "1,190,4,510,ActiveTrader,7,3,Buy,100000,1000,99000,Active,2000",
            "1,194,4,510,ActiveTrader,7,4,Buy,100000,25900,74100,Active,26900",
            "1,196,4,510,ActiveTrader,8,0,Sell,700,0,700,Active,26900",
        ]
        data = snapshots(rows)
        self.assertEqual(data[193]["remaining"], 99000)
        self.assertEqual(data[194]["filled"], 25900)
        self.assertEqual(data[195], data[194])
        self.assertEqual(data[196]["plan"], 8)
        with self.assertRaises(ValueError):
            snapshots([*rows, rows[-1].replace(",700,Active", ",100,Active")])

    def test_only_same_tick_active_and_other_owner_count(self):
        logs = [
            "O,1,194,4,N,P,B,24900,510",
            "O,1,194,4,B,P,P,4900,510,513,194,187,19785,98,62",
            "O,1,194,4,S,P,P,200,510,515,194,194,19785,98,69",
        ]
        self.assertEqual(pulse(logs)[194], [24900, 4900])
        with self.assertRaises(ValueError):
            pulse(logs[1:])

    def test_three_actual_declines_must_match_on_both_paths(self):
        x = dict(qty=100, prev=200, close=199)
        pairs = {(7, d, "600101"): (x, x) for d in range(1, 6)}
        from gallery import after_declines

        self.assertEqual(after_declines(pairs), [(7, 4, "600101"), (7, 5, "600101")])
        for bad in (dict(x, qty=0), dict(x, close=200)):
            pairs[7, 3, "600101"] = (x, bad)
            self.assertEqual(after_declines(pairs), [])

    def test_distinct_plan_changes_prefer_newer_id_even_if_logs_sorted_differently(
        self,
    ):
        rows = [
            "day,tick,stock,owner,style,plan,version,side,target,filled,remaining,status,held",
            "1,194,4,510,ActiveTrader,8,1,Sell,500,0,500,Active,26900",
            "1,194,4,510,ActiveTrader,7,4,Buy,25900,25900,0,Completed,26900",
        ]
        self.assertEqual(snapshots(rows)[194]["plan"], 8)
        with self.assertRaises(ValueError):
            snapshots([rows[0], rows[1], rows[1]])

    def test_first_orders_before_the_control_window_and_cancellation_remain_visible(
        self,
    ):
        rows = [
            "day,tick,stock,owner,style,plan,version,side,target,filled,remaining,status,held",
            "1,186,4,510,ActiveTrader,8,1,Buy,41999700,24900,41974800,Active,211153",
            "1,187,4,510,ActiveTrader,8,2,Buy,41999700,49800,41949900,Active,236053",
            "1,191,4,510,ActiveTrader,8,4,Buy,41999700,74700,41925000,Cancelled,260953",
        ]
        plans = snapshots(rows)
        self.assertEqual(plans[186]["remaining"] - plans[187]["remaining"], 24900)
        self.assertEqual(plans[194]["status"], "Cancelled")
        self.assertEqual(pulse(["O,1,187,4,N,P,B,24900,510"])[187], [24900, 0])
