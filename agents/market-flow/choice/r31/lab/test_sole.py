"""确保分叉前逐笔相同，换向只取真实申报。"""

from unittest import TestCase
from sole import prefix, turns


class SoleTests(TestCase):
    def test_missing_or_changed(self):
        a = ["F31,1,1,a", "F31,1,2,b"]
        self.assertEqual(prefix(a, a), (2, None, None))
        self.assertEqual(prefix(a, a[:1]), (1, a[1], None))
        self.assertEqual(prefix(a, a[::-1]), (0, a[0], a[1]))

    def test_day_and_owner(self):
        self.assertEqual(
            turns(
                [
                    (3, 1, 0, "Buy"),
                    (3, 1, 0, "Buy"),
                    (4, 2, 0, "Sell"),
                    (5, 1, 0, "Sell"),
                    (8, 1, 0, "Buy"),
                    (255, 1, 0, "Buy"),
                    (256, 1, 0, "Sell"),
                ]
            ),
            1,
        )
