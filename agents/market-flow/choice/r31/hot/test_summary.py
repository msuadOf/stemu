"""同股同日不可按观察户数重复计算。"""

from unittest import TestCase
from summary import panel


class Daily(TestCase):
    def test_stock_denominator(self):
        common = dict(
            day=1,
            seed=7,
            code="600610",
            owner=526,
            seen=10,
            submitted=1,
            buy=500,
            sell=0,
            signal_short=1,
            unconfirmed=8,
            active_Buy=100,
            seal=2,
            unseal=1,
        )
        rows = [dict(common, owner=o) for o in range(526, 532)]
        result = panel(rows)
        self.assertEqual(
            (
                result["days"],
                result["submitted"],
                result["buy"],
                result["active_days"],
                result["seals"],
                result["breaks"],
            ),
            (1, 6, 3000, 1, 2, 1),
        )
        for bad in (rows[:-1], rows + rows[:1], [dict(common, unseal=0)] + rows[1:]):
            with self.assertRaises(ValueError):
                panel(bad)

    def test_budget(self):
        from summary import purchases

        rows = [
            dict(tick="16", owner="526", side="Buy", qty="100", price="1200"),
            dict(tick="16", owner="526", side="Buy", qty="100", price="1100"),
            dict(tick="16", owner="526", side="Sell", qty="100", price="1250"),
        ]
        self.assertEqual(
            purchases(rows, {526: 10000000}), (230, 526, 16, 230000, 10000000)
        )
        with self.assertRaises(ValueError):
            purchases(rows, {526: 0})
