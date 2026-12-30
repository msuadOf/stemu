"""估值口径试验只变金额单位，按相同开局仓位核对清仓和回补。"""

import unittest
from reentry import cohort, validate


class ReentryTests(unittest.TestCase):
    def test_full_exits(self):
        initial = dict(seed=7, owner=505, code="600610", start=900, reverse=0)
        validate([initial], [initial])
        for k in initial:
            with self.assertRaises(ValueError):
                validate([initial], [dict(initial, **{k: -1})])
        with self.assertRaises(ValueError):
            validate([initial], [initial, initial])

    def test_accounting(self):
        r = dict(
            exits=3,
            reentered=2,
            previous=1,
            new_plan_order=1,
            new_t_order=0,
            observations=25,
            strong=8,
            gate_below=17,
        )
        events = [
            dict(entry_tick=7),
            dict(entry_tick=18),
            dict(entry_tick=0, sent=0, plan=0, strong=0, observations=5),
        ]
        phases = cohort([r], events)
        self.assertEqual((phases["bought"], phases["below"]), (2, 1))
        for k in r:
            with self.assertRaises(ValueError):
                cohort([dict(r, **{k: r[k] + 1})], events)

    def test_time_and_account_denominators(self):
        from reentry import horizon

        person = dict(seed=42, owner=505, code="600101")

        def event(start, end):
            return dict(person, exit_tick=start, entry_tick=end)

        entries = [
            event(1, 256),
            event(265, 521),
            event(24 * 255, 0),
            dict(event(24 * 255 + 1, 0), owner=510),
        ]
        rows = [
            dict(person, exits=3, reentered=2, unfilled=1, full_day=3, next_day=2),
            dict(
                person,
                owner=510,
                exits=1,
                reentered=0,
                unfilled=1,
                full_day=0,
                next_day=0,
            ),
        ]
        self.assertEqual(
            horizon(rows, entries),
            dict(
                accounts=2,
                with_exit=2,
                unfilled=2,
                full_day=3,
                next_day=2,
                within_255=1,
                first_eligible=1,
                first_255=1,
            ),
        )
        for key in ("exits", "unfilled", "full_day", "next_day", "owner"):
            with self.assertRaises(ValueError):
                horizon([dict(rows[0], **{key: 99}), rows[1]], entries)
        for bad in (event(1, 1), event(0, 100), event(1, 6376), event(265, 400)):
            with self.assertRaises(ValueError):
                horizon(rows, [bad, *entries[1:]])
