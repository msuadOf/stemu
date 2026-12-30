"""确保撤停、跨日记忆及单项替换的归因边界正确。"""

import unittest
from carry import would_defer, withdrawal, pivots, reentry


class Cases(unittest.TestCase):
    def test_new_day_vs_new_evidence(self):
        self.assertTrue(would_defer("carry", 1, 2, 5000, 5300, 400, -5000, -5999, 1000))
        self.assertFalse(
            would_defer("remember", 1, 2, 5000, 5300, 400, -5000, -5999, 1000)
        )
        self.assertFalse(
            would_defer("carry", 1, 2, 5000, 5300, 400, -5000, -6000, 1000)
        )
        self.assertFalse(
            would_defer("carry", 1, 2, 5000, 5300, 300, -5000, -5999, 1000)
        )
        self.assertTrue(
            would_defer("exit_fixed", 1, 1, 5000, 5300, 400, -5000, -5000, 1000)
        )

    def test_bad_day_or_quantity(self):
        with self.assertRaises(ValueError):
            would_defer("carry", 2, 1, 5000, 5100, 200, -5000, -5000, 1000)
        with self.assertRaises(ValueError):
            would_defer("carry", 1, 1, 5000, 5100, 5200, -5000, -5000, 1000)
        with self.assertRaises(ValueError):
            would_defer("bad", 1, 1, 5000, 5100, 200, -5000, -5000, 1000)

    def test_withdrawal(self):
        self.assertEqual(withdrawal(-3001, -1999, 2000, 1000), "weak")
        self.assertEqual(withdrawal(-3001, 0, 2000, 1000), "nonnegative")
        self.assertEqual(withdrawal(-3001, 2000, 2000, 1000), "buy")
        with self.assertRaises(ValueError):
            withdrawal(-3001, -2000, 2000, 1000)
        with self.assertRaises(ValueError):
            withdrawal(-2100, -1999, 2000, 1000)

    def test_component_swap(self):
        prev = [None, 0, 8000, 4000, 0]
        current = [None, 0, -6000, 4000, 0]
        weights = [5000, 0, 4000, 1000, 0]
        self.assertEqual(pivots(prev, current, weights, 2000), ["pv"])
        self.assertEqual(pivots([None, 0, -3500, 4000, 0], current, weights, 2000), [])

    def test_inventory_and_evidence(self):
        self.assertEqual(reentry(3000, 3200, 200, -3000, -3000, 1000), "refilled")
        self.assertEqual(reentry(3000, 3000, 200, -3000, -4000, 1000), "worse")
        self.assertEqual(reentry(3000, 3000, 200, -3000, -3999, 1000), "over")

    def test_score_floor(self):
        from carry import unreachable

        self.assertTrue(unreachable(-9001, 1000))
        self.assertFalse(unreachable(-9000, 1000))
        with self.assertRaises(ValueError):
            unreachable(-10001, 1000)

    def test_price_volume_atoms(self):
        from carry import atoms

        current = [None, -5640, -4833, 858, 0]
        weights = [6275, 987, 890, 870, 978]
        reasons = atoms(
            (9, 15.501452987425958, -0.9609390811576604),
            (0, 15.445584699894043, -0.9665512122711529),
            current,
            weights,
            2000,
        )
        self.assertEqual(reasons, ["ret", "signed_volume"])
        with self.assertRaises(ValueError):
            atoms((9, 15.5, -0.96), (0, 15.4, -0.95), current, weights, 2000)

    def test_market_scope(self):
        from carry import market

        row = dict(
            zero=100, two=11, frozen60=0, jump100=1, no_trade=0, missing_bid=2, own=0
        )
        rows = {(code, d): row for d in range(25) for code in ("300260", "600101")}
        self.assertEqual(market(rows, "300260")["zero_minutes"], 2500)
        with self.assertRaises(ValueError):
            market(rows, "000812")
        with self.assertRaises(ValueError):
            market(rows | {("300260", 0): dict(row, own=1)}, "300260")

    def test_floor_observations(self):
        from carry import watch

        notices = {
            (517, 2, 259): (2, 0, 196240, -9133, 1000, 1, 207440, 30100, -9121, 1, 1),
            (517, 2, 497): (2, 0, 196240, -9133, 1000, 1, 225540, 28900, -8056, 0, 1),
        }
        [row] = watch(316, 7, notices)
        self.assertEqual(
            (row["wait"], row["release"], row["end_target"]), (1, 497, 196640)
        )
        notices.pop((517, 2, 497))
        self.assertFalse(watch(316, 7, notices)[0]["release"])
