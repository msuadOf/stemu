"""分开相邻实成价格跳动与同一主动委托的跨档跨度。"""

import unittest
from moments import confirm, match


def line(**kwargs):
    r = dict(
        scope="all",
        seed="503",
        code="600101",
        date="2030-01-16",
        price="200",
        version="main",
        field="jump_max_bp",
        peak="100",
        first_tick="16",
        last_tick="44",
        first_price="10000",
        last_price="10100",
        first_qty="100",
        last_qty="100",
        first_side="B",
        last_side="S",
        first_order="1234",
        last_order="2345",
        first_motive="P",
        last_motive="T",
        first_owner="504",
        last_owner="515",
        active_qty="",
    )
    return r | kwargs


class Moments(unittest.TestCase):
    def test_endpoints(self):
        r = confirm(line())
        self.assertEqual((r["first_price"], r["last_price"]), (10000, 10100))
        with self.assertRaises(ValueError):
            confirm(line(first_tick="135", last_tick="136"))
        with self.assertRaises(ValueError):
            confirm(line(peak="100.001"))

    def test_one_order(self):
        r = line(
            field="spread_max_bp",
            last_tick="16",
            last_side="B",
            last_order="1234",
            last_owner="504",
            last_motive="P",
            active_qty="300",
        )
        self.assertEqual(confirm(r)["active_qty"], 300)
        for bad in [
            dict(last_order="567"),
            dict(last_owner="500"),
            dict(last_tick="17"),
            dict(active_qty="50"),
        ]:
            with self.assertRaises(ValueError):
                confirm(r | bad)

    def test_levels(self):
        r = line(
            field="levels_max",
            last_tick="16",
            last_side="B",
            last_order="1234",
            last_owner="504",
            last_motive="P",
            active_qty="400",
            peak="3",
        )
        self.assertEqual(confirm(r)["peak"], 3)
        with self.assertRaises(ValueError):
            confirm(r | dict(peak="3.5"))

    def test_reconcile(self):
        fields = (
            "two both one qty no_trade missing_bid both_missing frozen60 bid60".split()
        )
        first = {f: "1" for f in fields} | dict(lower="17")
        second = {f: 1 for f in fields} | dict(touch=1)
        match(first, second)
        with self.assertRaises(ValueError):
            match(first, second | dict(touch=0))
        with self.assertRaises(ValueError):
            match(first, second | dict(qty=100))
