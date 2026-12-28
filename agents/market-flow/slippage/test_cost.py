"""价差、成交偏离和委托是否成交各自独立。"""
import unittest
from cost import Book


class TestBook(unittest.TestCase):
    def test_cross_and_walk(self):
        for side, price, second in [('Buy', 1010, 1012), ('Sell', 1000, 998)]:
            b = Book()
            b.quote(1000, 1010)
            b.submit(1, side, 'Retail')
            b.trade(1, 2, price, 100, False)
            self.assertEqual(b.data['Retail']['slip'], 0)
            b.quote(998, 1012)
            b.trade(1, 3, second, 200, False)
            r = b.data['Retail']
            self.assertEqual((r['slip'], r['half_x2'], r['active_qty']), (400, 3000, 300))
            self.assertEqual(r['improved'], 0)

    def test_improvement_can_wait_or_fill(self):
        b = Book()
        b.quote(1000, 1010)
        b.submit(1, 'Buy', 'Retail')
        b.quote(1001, 1010)
        r = b.data['Retail']
        self.assertEqual((r['improved'], r['concession'], r['filled']), (1, 1, 0))
        b.submit(2, 'Sell', 'Hot')
        b.trade(2, 1, 1001, 100, True)
        self.assertEqual(r['filled'], 0)
        b.trade(2, 1, 1001, 100, False)
        self.assertEqual((r['filled'], r['improved_filled']), (1, 1))

    def test_one_sided_and_cancel_do_not_count(self):
        b = Book()
        b.quote(None, 1010)
        b.submit(1, 'Buy', 'Retail')
        b.quote(1001, 1010)
        b.submit(2, 'Sell', 'Retail')
        b.pending = None
        b.quote(1001, 1009)
        self.assertEqual(b.data['Retail']['improved'], 0)

    def test_tick_sequence_and_reference_are_checked(self):
        from cost import validate_tick, best
        validate_tick(16, 0)
        with self.assertRaises(ValueError):
            validate_tick(16, 1)
        self.assertEqual(best(dict(bid_cents='1000', ask_cents=None)), (1000, None))
        b = Book()
        b.quote(1000, 1010)
        b.submit(1, 'Buy', 'Retail')
        with self.assertRaises(ValueError):
            b.trade(1, 2, 1011, 100, False, (1000, 1011))
