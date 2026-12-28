"""区分持续宽价差和边界快照，避免将缺档或隔夜拼接进同一段。"""
import unittest
from width import Window


class WidthTest(unittest.TestCase):
    def test_run(self):
        w = Window()
        for bid, ask in [(1000,1010),(1000,1011),(1000,None),(1000,1010),(1000,1009)]:
            w.step(bid, ask)
        self.assertEqual((w.wide, w.runs, w.peak, w.both), (3,2,2,4))

    def test_boundary(self):
        w = Window()
        w.step(1001,1011)
        w.step(1001,1012)
        self.assertEqual(w.wide, 1)
        with self.assertRaises(ValueError):
            w.step(1000,999)
