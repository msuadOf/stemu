"""同一开局资金和持仓是比较主动通道的前提。"""

import unittest

from control import match_opening


class ControlTests(unittest.TestCase):
    def test_identical_assets_even_if_ending_inventory_changes(self):
        a = [
            {
                "day": "1",
                "code": "600610",
                "owner": "1",
                "kind": "Retail",
                "cash0": "12000",
                "qty0": "300",
                "qty1": "100",
            }
        ]
        match_opening(a, [dict(a[0], qty1="400")])
        for field in ("cash0", "qty0", "code", "owner", "kind"):
            with self.assertRaises(ValueError):
                match_opening(a, [dict(a[0], **{field: "123"})])
        with self.assertRaises(ValueError):
            match_opening(a, a + a)
