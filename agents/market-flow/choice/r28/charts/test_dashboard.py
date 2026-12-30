"""R28 图廊的五股分解、样本匹配与版本名称。"""

import unittest

import dashboard as view


class Dashboard(unittest.TestCase):
    def setUp(self):
        self.books = {
            (code, day): dict(
                missing_bid=day, touch=int(day == 3), no_trade=int(day == 2), two=1
            )
            for code in view.old.tail.CODES
            for day in range(1, 41)
        }

    def test_days_1_to_25_only(self):
        self.books["600610", 26]["touch"] = 1
        window = view.window(self.books)
        self.assertEqual(len(window["stocks"]), 5)
        self.assertEqual(len(window["stocks"]["000812"]), 25)
        self.assertEqual(
            window["total"], dict(missing_bid=1625, touch=5, no_trade=5, two=125)
        )

    def test_missing_stock_day(self):
        del self.books["600610", 25]
        with self.assertRaisesRegex(ValueError, "股票日"):
            view.window(self.books)

    def test_invalid_missing_count(self):
        self.books["002156", 2]["missing_bid"] = 238
        with self.assertRaisesRegex(ValueError, "缺买一"):
            view.window(self.books)

    def test_duplicate_a_rejected(self):
        a = [0, 1, 2, 3]
        b = [1, 4, 3, 5]
        self.assertEqual(view.merge(a, b), a + b)
        for arm in (0, 2):
            wrong = b.copy()
            wrong[arm] = -1
            with self.assertRaisesRegex(ValueError, "候选 A"):
                view.merge(a, wrong)

    def test_check_seed(self):
        window = view.window(self.books)
        seed = dict(window["total"], days=125)
        view.check_seed(window, seed)
        for key in seed:
            with self.assertRaisesRegex(ValueError, "种子"):
                view.check_seed(window, {**seed, key: -1})

    def test_page_labels(self):
        original = "R25 · ← R25 总览 R22 统一 " + view.old.portal.NAMES["both"]
        for key in ("a", "b"):
            title = view.rename(original, key)
            left, right = view.PAIRS[key]
            self.assertEqual(
                title, f"R28 · ← R28 总览 {view.LABELS[left]} {view.LABELS[right]}"
            )

    def test_overnight_inventory(self):
        self.assertEqual(
            view.inventory(dict(eligible="100", next_sold="25", open_bp="-35.167")),
            dict(unsold=75, open_bp=-35.167),
        )
        self.assertEqual(
            view.inventory(dict(eligible="100", next_sold="100", open_bp="")),
            dict(unsold=0, open_bp=None),
        )

    def test_overnight_inventory_invalid(self):
        for sold, bp in ((101, "0"), (99, ""), (100, "-1"), (-1, "1")):
            with self.assertRaises(ValueError):
                view.inventory(dict(eligible="100", next_sold=str(sold), open_bp=bp))

    def test_render_escapes_script_and_preserves_controls(self):
        html = view.render({"unsafe": "</script>"}, [])
        self.assertIn("\\u003c/script>", html)
        for element in ("matrix", "overview", "stocks", "day", "minute"):
            self.assertEqual(html.count(f'id="{element}"'), 1)
        self.assertNotIn("<!--", html)
        self.assertNotIn("加入开局股数预算", html)

    def test_home_explains_both_source_fields(self):
        page = view.render({}, [])
        self.assertIn("Submitted", page)
        self.assertIn("同拍被拒", page)
        self.assertIn("不计挂卖余量", page)
