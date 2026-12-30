"""同一时点下的混合买一、真实余量、主动撤余与下档。"""

import unittest
from ext import project, signals, compare


class Book(unittest.TestCase):
    def test_partial(self):
        bids = [(1139, 526, 29300)]
        asks = [(1141, 530, 5600)]
        self.assertEqual(project(526, bids, asks), (1139, 29300, 29300, 0, -1.0, 0))
        bids.append((1139, 528, 2000))
        self.assertEqual(
            project(526, bids, asks), (1139, 31300, 29300, 1139, -3600 / 7600, 1139)
        )

    def test_no_hidden_sixth(self):
        self.assertEqual(
            project(
                526, [(p, 526, 10) for p in range(50, 45, -1)] + [(45, 528, 100)], []
            ),
            (50, 10, 10, 0, 0.0, 45),
        )

    def test_signals(self):
        # 无外部买家时不得产生反手或叠加委托。
        self.assertEqual(signals((1139, 100, 100, 0, -1.0, 0), 0, 0, True), "hold")
        with self.assertRaises(ValueError):
            signals((1139, 100, 100, 0, -1.0, 0), 1139, 0, True)
        self.assertEqual(
            signals((1139, 100, 100, 1137, -0.1, 1137), 1137, 0, True), "sell"
        )
        with self.assertRaises(ValueError):
            signals((1139, 100, 100, 1137, -0.1, 1137), 1139, 0, True)
        self.assertEqual(
            signals((1139, 300, 100, 1139, -0.8, 1139), 1139, 0, True), "mixed"
        )

    def test_prefix(self):
        self.assertEqual(compare(["F31,1,3,x"], ["F31,1,3,x"]), (1, 0))
        self.assertEqual(compare(["F31,1,3,x"], ["F31,1,3,y"]), (0, 3))
        self.assertEqual(compare(["F31,1,3,x"], []), (0, 3))

    def test_floor(self):
        self.assertEqual(
            signals((1139, 300, 300, 1137, -0.1, 1137), 1139, 0, False, 1135, 1000),
            "hold",
        )
        self.assertEqual(
            signals((1139, 300, 300, 1137, -0.1, 1137), 0, 0, True, 1100, 0), "hold"
        )
        with self.assertRaises(ValueError):
            signals((1139, 300, 300, 1137, -0.1, 1137), 0, 0, True, 1100, 1000)
