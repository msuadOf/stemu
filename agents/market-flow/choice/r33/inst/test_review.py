"""按股减仓、旧单撤余及重开间隔对账。"""

import unittest

from review import cancelled, quantity, reopened, valid_signal


class ReviewTests(unittest.TestCase):
    def test_scale(self):
        self.assertEqual(quantity(196585, -7915, 875), 13600)
        self.assertEqual(quantity(99, -10000, 10000), 99)
        self.assertEqual(quantity(99, -9999, 10000), 0)
        with self.assertRaises(ValueError):
            quantity(1000, 1000, 875)

    def test_signal(self):
        self.assertTrue(valid_signal(-3000, -1700, 2000, 1000))
        self.assertTrue(valid_signal(-3000, 0, 2000, 3001))
        self.assertFalse(valid_signal(-3000, -2000, 2000, 500))
        self.assertFalse(valid_signal(-2100, -1600, 2000, 501))
        self.assertFalse(valid_signal(-4000, None, 2000, 1000))

    def test_receipt(self):
        r = dict(
            owner=503,
            stock=2,
            plan=1,
            tick=5,
            side="Sell",
            qty=500,
            filled=100,
            end=9,
            reason="Voluntary",
        )
        self.assertEqual(cancelled(r, 503, 2, 1, 9), 400)
        for key, bad in dict(
            owner=504,
            stock=1,
            plan=2,
            tick=9,
            side="Buy",
            filled=500,
            end=8,
            reason="Expired",
        ).items():
            with self.assertRaises(ValueError):
                cancelled({**r, key: bad}, 503, 2, 1, 9)

    def test_reopen(self):
        self.assertEqual(reopened([1, 9, 30], 7), 2)
        self.assertIsNone(reopened([1, 9, 30], 60))
        with self.assertRaises(ValueError):
            reopened([1, 9, 30], 30)


class FreezeTests(unittest.TestCase):
    def test_book(self):
        from freeze import book

        ticks = [dict(tick=i, qty=0, bid="100", ask="101") for i in range(1, 256)]
        ticks[16]["bid"] = ""
        self.assertEqual(book(ticks)["two"], 236)
        with self.assertRaises(ValueError):
            book(ticks[1:])
        ticks[0]["qty"] = 100
        with self.assertRaises(ValueError):
            book(ticks)
