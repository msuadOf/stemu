"""核验复看窗口、记忆锚点、强否决和撤单回报。"""

import unittest
from types import SimpleNamespace as NS
from repeat import via_memory, window, revoke, receipt, changed_fact


def sample(t):
    return NS(
        tick=t,
        code=1,
        owner=220,
        bid=194,
        ask=195,
        held=200,
        cost=180,
        score="42",
        trades=8,
        motive="BaselinePositioning",
        want=300,
        delta=300,
    )


class Test(unittest.TestCase):
    def test_window(self):
        self.assertTrue(window(sample(120), sample(135), {135}))
        self.assertFalse(window(sample(120), sample(135), {120}))
        self.assertFalse(window(sample(134), sample(136), set()))
        self.assertFalse(window(sample(115), sample(131), set()))

    def test_memory(self):
        old, now = sample(50), sample(51)
        self.assertTrue(via_memory(old, now, (1, 50, 0, 1), set()))
        self.assertFalse(via_memory(old, now, (1, 50, 1, 1), set()))
        for change in [dict(trades=9), dict(held=0), dict(score="41"), dict(want=-300)]:
            other = NS(**{**vars(now), **change})
            with self.assertRaises(ValueError):
                via_memory(old, other, (1, 50, 0, 1), set())

    def test_revoke(self):
        self.assertTrue(revoke("veto", 100, 200))
        self.assertTrue(revoke("veto", -100, -200))
        self.assertFalse(revoke("trim", 100, 200))
        self.assertFalse(revoke("wait", 100, 200))
        self.assertFalse(revoke("veto", 100, -200))

    def test_receipt(self):
        self.assertEqual(receipt(200, [(1, 100), (2, 100)]), 2)
        for xs in [[(1, 100), (1, 100)], [], [(1, 300)]]:
            with self.assertRaises(ValueError):
                receipt(200, xs)

    def test_other_reasons_are_separate(self):
        from repeat import motive_pair

        a, b = sample(33), sample(35)
        self.assertEqual(motive_pair(a, b), "both_baseline")
        b.motive = "Pullback"
        self.assertEqual(motive_pair(a, b), "switch")
        a.motive = "Pullback"
        self.assertEqual(motive_pair(a, b), "same_other")

    def test_change_classifies_new_print_separately(self):
        a, b = sample(34), sample(35)
        self.assertEqual(changed_fact(a, b), "same")
        b.score = "20"
        self.assertEqual(changed_fact(a, b), "score")
        b.ask = 194
        self.assertEqual(changed_fact(a, b), "quote")
        b.trades += 1
        self.assertEqual(changed_fact(a, b), "print")
