import unittest
from tables import join_tail, delta


class Tables(unittest.TestCase):
    def test_do_not_count_a_terminal_purchase_as_eligible(self):
        a = dict(
            days="25",
            eligible="100",
            next_sold="30",
            two="20",
            no_trade="1",
            lower="2",
            next_pct="30",
            next_return_bp="50",
        )
        b = dict(
            days="25",
            eligible="100",
            next_sold="30",
            two="20",
            no_trade="1",
            touch="2",
            sold_pct="30",
            sold_bp="50",
            max_next="80",
            events="24",
        )
        self.assertEqual(join_tail(a, b)["max_pct"], 80)
        for bad in [
            dict(max_next="29"),
            dict(next_sold="31"),
            dict(sold_bp="51"),
            dict(touch="3"),
        ]:
            with self.assertRaises(ValueError):
                join_tail(a, {**b, **bad})

    def test_paired_change_does_not_hide_missing_observations(self):
        a = [{"x": "2"}, {"x": "3"}, {"x": ""}]
        b = [{"x": "1"}, {"x": "6"}, {"x": "2"}]
        self.assertEqual(delta(a, b, "x"), (1, 0, 1, 1, 1))
        with self.assertRaises(ValueError):
            delta(a, b[:2], "x")
