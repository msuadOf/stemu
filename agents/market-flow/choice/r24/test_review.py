"""只按已知风格的真实计划卖单识别撤回意图。"""

import unittest
from review import measure


class Review(unittest.TestCase):
    def test_wait_and_reissue(self):
        rows = [
            "X,C,19,4,505,3,0,2100,2100,3,19565,19564,19564,300,17179869219",
            "X,A,20,4,505,3,0,19564,100",
            "O,1,20,4,N,P,S,100,505",
            "O,1,20,4,S,R,P,100,90,505,18,20,19564,7,8",
        ]
        r = measure(rows, {505: "ActiveTrader"})
        self.assertEqual(
            (r["cancel"], r["active"], r["paid"], r["partial_proposal"]), (1, 100, 1, 1)
        )
        self.assertEqual(measure(rows, {505: "Growth"})["cancel"], 0)

    def test_one_minute_and_partial_fill(self):
        rows = ["X,C,19,4,505,3,0,2100,2000,1,19565,19564,19564,2000,17179869219"]
        r = measure(rows, {505: "ActiveTrader"})
        self.assertEqual(
            (r["one"], r["partial_proposal"], r["partial_fill"]), (1, 0, 1)
        )
        with self.assertRaises(ValueError):
            measure(rows, {})
