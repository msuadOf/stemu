"""验证分时与真实逐笔的主动方向、成交量及停顿。"""

import unittest
from cards import trace


class CardsTests(unittest.TestCase):
    def test_breakdown(self):
        rows = [
            "O,1,16,3,N,H,B,200,526",
            "O,1,16,3,B,H,T,200,526,503,16,15,1010,12,13",
            "O,1,16,3,S,P,R,50,502,3,15,16,1009,14,15",
            "O,1,16,4,N,T,B,100,512",
            "O,1,255,3,A,P,R,500,502,7,239,230,1010,16,17",
        ]
        points = [
            [16, 1009, None, 250, None, None, 200, 50],
            [17, 1009, None, 0, None, None, 0, 0],
            [255, 1010, None, 500, None, None, 0, 0],
        ]
        view = trace(rows, 1, 3, points)
        self.assertEqual(view[0], [[526, "H", 200], [3, "R", -50]])
        self.assertEqual(view[1:], [[], []])
        for change in [
            rows[:-1],
            rows * 2,
            [s.replace("B,H,T", "S,H,T") for s in rows],
        ]:
            with self.assertRaises(ValueError):
                trace(change, 1, 3, points)

    def test_same_owner(self):
        with self.assertRaises(ValueError):
            trace(
                ["O,1,16,3,B,T,P,100,505,505,16,1,123,1,2"],
                1,
                3,
                [[16, 123, None, 100, None, None, 100, 0]],
            )
