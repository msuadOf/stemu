"""R29 图廊仅显示逐拍观察到的盘口与成交。"""

import unittest
from gallery import summarize, check, read_keyed, relabel, minute, tail


def ticks():
    return [(t, 101, 102, 0, 0, 0) for t in range(16, 253)]


class GalleryTest(unittest.TestCase):
    def test_code_distinguishes_empty_trade_and_two(self):
        self.assertEqual(minute((16, None, None, 0, 0, 0)), "E")
        self.assertEqual(minute((16, None, 100, 0, 0, 0)), "Q")
        self.assertEqual(minute((16, None, 100, 100, 100, 0)), "G")
        self.assertEqual(minute((16, None, None, 200, 100, 100)), "B")
        self.assertEqual(minute((16, 100, 102, 200, 100, 100)), "T")
        self.assertEqual(minute((16, 100, None, 0, 0, 0)), ".")

    def test_lunch_resets_gap(self):
        series = ticks()
        series[90:150] = [(t, None, 102, 0, 0, 0) for t in range(106, 166)]
        day = tail.book(series)
        self.assertEqual(day["missing_bid"], 60)
        self.assertEqual(day["frozen60"], 0)
        series[:60] = [(t, None, 102, 0, 0, 0) for t in range(16, 76)]
        self.assertEqual(tail.book(series)["frozen60"], 1)

    def test_cv_recomputed_on_aggregate(self):
        x = summarize(
            {
                code: [
                    dict(
                        two=i,
                        missing_bid=0,
                        frozen60=0,
                        no_trade=0,
                        touch=0,
                        both_missing=0,
                        bid60=0,
                    )
                ]
                for i, code in enumerate(tail.CODES)
            }
        )
        self.assertAlmostEqual(x["cv"], 2**0.5 / 2)
        self.assertEqual(x["two"], 10)

    def test_duplicate_seed_fails(self):
        with self.assertRaises(ValueError):
            read_keyed([dict(seed="7")] * 2, ("seed",))

    def test_summary_mismatch_fails(self):
        with self.assertRaises(ValueError):
            check({"two": 4, "cv": 0.3333333}, {"two": "5", "cv": "0.333333"})
        with self.assertRaises(ValueError):
            check({"two": 4, "cv": 0.3333333}, {"two": "4", "cv": "0.7"})
        check({"two": 4, "cv": 0.3333333}, {"two": "4", "cv": "0.333333"})

    def test_zero_mean_is_not_zero_dispersion(self):
        check({"two": 0, "cv": None}, {"two": "0", "cv": ""})
        with self.assertRaises(ValueError):
            check({"two": 0, "cv": None}, {"two": "0", "cv": "0"})

    def test_template_replacement_ignores_payload(self):
        self.assertEqual(
            relabel("R25 · R22 统一 / 等待与重评组合 qR25R22", "实验"),
            "R29 · main / 实验 qR25R22",
        )


class PressureTest(unittest.TestCase):
    def test_conservation(self):
        from gallery import pressure_row

        row = dict(
            tick="271",
            stock="4",
            category="mixed",
            observed="3",
            clear_edge="1",
            details='{"not_due":21,"skip":1,"risk":1,"narrow_wait":2}',
        )
        r = pressure_row(row)
        self.assertEqual(r[:5], [271, 4, "mixed", 3, 1])
        for field, value in [
            ("tick", "256"),
            ("stock", "5"),
            ("observed", "4"),
            ("category", "risk"),
            ("clear_edge", "4"),
            ("details", '{"not_due":20}'),
        ]:
            with self.subTest(field=field), self.assertRaises(ValueError):
                pressure_row({**row, field: value})

    def test_unobserved(self):
        from gallery import pressure_row

        row = dict(
            tick="16",
            stock="1",
            category="not_due",
            observed="0",
            clear_edge="0",
            details='{"not_due":25}',
        )
        self.assertEqual(pressure_row(row)[2], "not_due")
        self.assertEqual(
            pressure_row(
                {**row, "category": "attention", "details": '{"not_due":24,"skip":1}'}
            )[2],
            "attention",
        )
