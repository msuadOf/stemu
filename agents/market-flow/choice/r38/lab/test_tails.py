import unittest
from tails import counts


class Tails(unittest.TestCase):
    def test_adverse_sides(self):
        move = dict(prior="1000", price="950", side="S", aggressor="T", kind="later")
        rows = [
            move,
            dict(move, side="B"),
            dict(move, side="B", price="1050"),
            dict(move, price="990", aggressor="R", kind="sweep"),
        ]
        x = counts(rows)
        self.assertEqual(
            (
                x["down100"],
                x["down500"],
                x["t_sell_down100"],
                x["t_buy_up100"],
                x["t_sell_down500"],
                x["sweep_down100"],
            ),
            (3, 2, 1, 1, 1, 1),
        )

    def test_missing_jump(self):
        with self.assertRaises(ValueError):
            counts(
                [dict(prior="1000", price="991", side="S", aggressor="T", kind="later")]
            )
