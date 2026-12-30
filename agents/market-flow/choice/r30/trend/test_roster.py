"""验证名册来自同一批账户，价格和处理分组不可混用。"""

import unittest
from roster import expected, validate, draw, stats, SEEDS


class Check(unittest.TestCase):
    def test_stream_is_stable(self):
        self.assertEqual(draw(0)[0], 0x9E3779B97F4A7C15)
        self.assertEqual(draw(0)[1], 0xE220A8397B1DCDAF)

    def test_r29_active_follow(self):
        for owner in range(505, 526, 5):
            row = expected(2001, owner, False)
            self.assertEqual(row["style"], "ActiveTrader")
            self.assertEqual(row["loss"], "PauseAndReview")
            self.assertEqual(row["reverse"], 0)

    def test_detection_of_missing_or_duplicate(self):
        rows = [expected(13, n, True) for n in range(501, 526)]
        validate(rows, 13, True)
        for broken in [rows[:-1], rows[:-1] + [rows[0]], rows + [rows[0]]]:
            with self.assertRaises(ValueError):
                validate(broken, 13, True)

    def test_detection_of_leakage(self):
        rows = [expected(42, n, False) for n in range(501, 526)]
        rows[0]["pause_bp"] += 1
        with self.assertRaises(ValueError):
            validate(rows, 42, False)

    def test_same_marginal_experiment(self):
        self.assertEqual(len(set(SEEDS)), 27)
        rows = []
        for seed in SEEDS:
            for owner in range(501, 526):
                a = expected(seed, owner, False)
                b = expected(seed, owner, True)
                for key in a.keys() - {"reverse", "split"}:
                    self.assertEqual(a[key], b[key])
                if owner % 5:
                    self.assertEqual(a["reverse"], b["reverse"])
                rows.append(b)
        self.assertEqual(stats(rows)["n"], 675)
        self.assertEqual(stats(rows)["hold"] + stats(rows)["pause"], 675)

    def test_permute_keeps_each_roster_count(self):
        for seed in SEEDS:
            base = [expected(seed, o, 0) for o in range(501, 526)]
            trial = [expected(seed, o, 2) for o in range(501, 526)]
            count = stats(base)["reverse"]
            self.assertEqual(stats(trial)["reverse"], count)
            ordered = sorted(
                (r["draw"], r["owner"]) for r in base if r["style"] == "ActiveTrader"
            )
            reverse = {o for _, o in ordered[:count]}
            self.assertEqual(reverse, {r["owner"] for r in trial if r["reverse"]})
            for a, b in zip(base, trial, strict=True):
                for key in a.keys() - {"reverse", "split"}:
                    self.assertEqual(a[key], b[key])

    def test_invalid_group(self):
        with self.assertRaises(ValueError):
            expected(42, 505, 3)
