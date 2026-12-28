"""零成交日要区分缺档、宽价差和实在没有订单。"""
from quiet import Book
import unittest


class TestBook(unittest.TestCase):
    def test_spread_and_arrivals(self):
        b = Book()
        b.quote([], [[102, 100]])
        b.quote([[100, 500]], [[102, 300]])
        b.quote([[101, 200]], [[102, 500]])
        self.assertEqual((b.ticks, b.both, b.nearest, b.changes), (3, 2, 1, 1))

    def test_locked_is_inconsistent(self):
        with self.assertRaises(ValueError):
            Book().quote([[100, 200]], [[100, 300]])
