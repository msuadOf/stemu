import unittest
from results import summarize_drop, matched, require_keys, validate_review


class TestResults(unittest.TestCase):
    def test_down(self):
        cases = [
            dict(
                prior=100,
                price=y,
                move=100 * (y - 100),
                tick=25,
                code="600101",
                day=4,
                seed=5,
                prior_tick=20,
            )
            for y in (125, 90, 89, 102)
        ]
        row = summarize_drop(cases, 4)
        self.assertEqual(
            (row["drop_bp"], row["price"], row["down500"], row["down1000"]),
            (-1100, 89, 2, 2),
        )
        with self.assertRaises(ValueError):
            summarize_drop(cases, 3)
        with self.assertRaises(ValueError):
            summarize_drop(cases[:1], 1)

    def test_pairs(self):
        a = {i: {"x": i} for i in range(7)}
        b = {i: {"x": 3} for i in range(7)}
        self.assertEqual(matched(a, b, "x"), (3, 1, 3, 0))
        with self.assertRaises(ValueError):
            require_keys(a, range(6))

    def test_pct(self):
        row = dict(reversed=1, reviewed=3, reverse_pct=33.3333)
        validate_review(row)
        with self.assertRaises(ValueError):
            validate_review(dict(row, reverse_pct=33.3))
