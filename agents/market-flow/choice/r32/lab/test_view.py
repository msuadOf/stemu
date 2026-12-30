"""按逐笔顺序展示同拍内的成交价格与对手。"""

from unittest import TestCase
from view import legs


class Legs(TestCase):
    def test_order(self):
        lines = [
            "O,8,93,1,B,R,P,2000,335,503,93,32,2542,10,11",
            "O,8,93,1,S,T,R,1200,522,450,22,93,2516,12,13",
        ]
        points = [[93, 2516, None, 3200, 2516, 2542, 2000, 1200]]
        self.assertEqual(
            legs(lines, 8, 1, points),
            [[[335, "R", 2000, 2542, 503], [450, "R", -1200, 2516, 522]]],
        )
        with self.assertRaises(ValueError):
            legs(lines[::-1], 8, 1, points)

    def test_call(self):
        self.assertEqual(
            legs(
                ["O,1,10,0,A,R,P,100,20,505,2,7,502,5,6"],
                1,
                0,
                [[10, 502, None, 100, None, None, 0, 0]],
            ),
            [[]],
        )
