"""游资卖出时逐档扣本人的研究反事实。"""

from unittest import TestCase
from shadow import visible, counter


class External(TestCase):
    def test_visible(self):
        book = [
            (100, 526, 400),
            (100, 527, 100),
            (99, 526, 300),
            (98, 528, 50),
            (97, 528, 200),
            (96, 528, 200),
            (95, 527, 1000),
        ]
        self.assertEqual(
            visible(book, 526, True), [(100, 100), (98, 50), (97, 200), (96, 200)]
        )
        self.assertEqual(
            visible(book, 526, False), [(95, 1000), (96, 200), (97, 200), (98, 50)]
        )
        self.assertEqual(visible([(99, 526, 200)], 526, False), [])

    def test_direction(self):
        self.assertEqual(
            counter([], [(1141, 200)], 1093, 1639, 1139, True), ("rescue", 1142)
        )
        self.assertEqual(
            counter([], [(1141, 200)], 1093, 1639, 1139, False), ("wait", 0)
        )
        self.assertEqual(
            counter([(1136, 100)], [(1141, 500)], 1093, 1639, 1139, True), ("wait", 0)
        )
        self.assertEqual(
            counter([(1136, 500)], [(1141, 100)], 1093, 1639, 1139, True),
            ("sell", 1136),
        )
        self.assertEqual(
            counter([(1095, 500)], [(1141, 100)], 1093, 1639, 1139, True), ("wait", 0)
        )
