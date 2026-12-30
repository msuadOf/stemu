"""开局历史归因的输入完整性、时点与方向判定。"""

from unittest import TestCase

from bias import align, evaluate, read_openings, snapshots


class History(TestCase):
    def test_input_has_all_pairs(self):
        with self.assertRaises(ValueError):
            read_openings([], [12])

    def test_before_day_filters_empty(self):
        days = [(100, 110, 1), (110, 110, 0), (110, 111, 3)]
        self.assertEqual(list(snapshots(100, days)), [[], [110], [110]])
        with self.assertRaises(ValueError):
            list(snapshots(100, [(100, 110, 0)]))
        with self.assertRaises(ValueError):
            list(snapshots(100, [(105, 110, 4)]))

    def test_history_only_direction(self):
        up = list(range(41, 101))
        down = list(range(159, 99, -1))
        sample = evaluate(up, [down, [100] * 60], [])
        self.assertEqual(sample["opposite"], 1)
        self.assertEqual(sample["flat"], 0)
        self.assertEqual(sample["synthetic"], 60)
        self.assertGreater(sample["technical"], 0)
        with self.assertRaises(ValueError):
            evaluate(up, [down[:-1]], [])
        with self.assertRaises(ValueError):
            evaluate(up, [[101] * 60], [])

    def test_history_rolls_out(self):
        up = list(range(41, 101))
        rest = [[100] * 60]
        self.assertEqual(evaluate(up, rest, [100] * 13)["synthetic"], 47)
        final = evaluate(up, rest, [100] * 60)
        self.assertEqual(final["synthetic"], 0)
        self.assertEqual(final["technical"], final["flat"])
        self.assertEqual(final["opposite"], 0)

    def test_rescale_anchor_half_even(self):
        self.assertEqual(align([3, 5, 6], 3), [2, 2, 3])

    def test_older_history_keeps_recent_twenty(self):
        from bias import older_history

        old = [110] * 40 + [101] * 20
        target = [90] * 40 + [202] * 20
        self.assertEqual(older_history(old, target), [220] * 40 + [202] * 20)
        self.assertEqual(older_history(old, old), old)

    def test_live_score_check(self):
        from bias import live_scores

        lines = [f"D29,3316,{i},501,10,20,30,{-i},0" for i in range(5)]
        self.assertEqual(live_scores(lines)["600101"], -3)
        with self.assertRaises(ValueError):
            live_scores(lines[:-1] + [lines[0]])
