import unittest
from response import size, pressure, trace


class Response(unittest.TestCase):
    def test_rounding_and_wait(self):
        self.assertEqual(size(300, 10000, 9999, 9999), 300)
        self.assertEqual(size(300, 2500, 5000, 0), 0)
        self.assertEqual(size(300, 2500, 0, 5000), 100)
        self.assertEqual(size(300, 2500, 0, 4999), 200)
        for args in [(0, 5000, 0, 0), (102, 5000, 0, 0), (100, 10001, 0, 0)]:
            with self.assertRaises(ValueError):
                size(*args)

    def test_no_same_day_or_future_funds(self):
        self.assertEqual(pressure(7, {1: 60, 7: 500, 9: 100}), 10000)
        self.assertEqual(pressure(7, {2: 60, 6: 120, 7: 500, 9: 100}), 4615)

    def test_match_real_buy_order_and_delayed_fill(self):
        z = trace(
            [
                "Y,16,0,512,narrow,100,10000,145,500,100",
                "O,1,16,0,N,T,B,100,512",
                "O,1,19,0,S,T,R,40,512,1,16,19,1100,56,52",
            ],
            25,
        )
        r = z[1, 0, 512, "narrow"]
        self.assertEqual((r["original"], r["accepted"], r["filled"]), (100, 100, 40))

    def test_duplicate_and_invented_recovery_fail(self):
        x = "Y,16,0,512,dip,100,10000,0,0,100"
        for signals in [
            [x, x],
            [x, "O,1,16,0,N,T,B,200,512"],
            ["Y,16,0,512,dip,100,9000,0,0,100"],
        ]:
            with self.assertRaises(ValueError):
                trace(signals, 25)

    def test_match_aged_cash_when_sold_zero(self):
        x = ["L,1,512,0,0,100,10000,5", "Y,271,0,512,dip,300,6666,0,0,300"]
        r = trace(x, 25)[2, 0, 512, "dip"]
        self.assertEqual((r["verified_no_sale"], r["discounted"]), (1, 1))
