import unittest
from sizing import check, measure, opening


class Sizing(unittest.TestCase):
    def test_symmetric_size_effect_and_rounding(self):
        self.assertEqual(measure(100000, 500000, 0.4, 40000), (500, 2600))
        self.assertEqual(measure(500000, 100000, 0.4, 40000), (2600, 500))
        self.assertEqual(measure(500000, 100000, 0.15, 100), (100, 100))
        self.assertEqual(measure(0, 100, 1.0, 40000), (100, 100))
        self.assertEqual(measure(500000, 10000000, 1.0, 0), (0, 0))

    def test_rebuild_own_opening_from_day_one(self):
        x = [
            "J27,512,0,123",
            "I,1,000812,0,Inst,512,7550,10000000,143",
            "L,1,512,0,0,100,1000,1",
            "L,1,512,0,1,80,1000,1",
        ]
        self.assertEqual(opening(x, {(0, 512)}), {(0, 512): 123})
        for data in [x[:-1], x + [x[0]], x[1:]]:
            with self.assertRaises(ValueError):
                opening(data, {(0, 512)})

    def test_discount_and_other_records(self):
        z = "Z,17,0,512,300000,1000000,1,40000,3000"
        y = "Y,17,0,512,dip,3000,2500,0,0,1500"
        a = "O,1,17,0,N,T,B,1500,512"
        b = "O,1,30,0,S,T,P,200,512,519,17,25,7550,1,2"
        k = {(0, 512): 300000}
        r = check(["Z,16,0,100,101,0", z, y, a, b], k, True, 1)
        self.assertEqual(r[1, 0, 512]["filled"], 200)
        self.assertEqual(r[1, 0, 512]["shadow"], 10000)
        for signals in [
            [z, z],
            [z, a],
            [z, y, a, b.replace(",200,", ",1600,")],
            [z.replace("300000", "900000"), y],
            [z, y.replace(",3000,", ",2300,")],
        ]:
            with self.assertRaises(ValueError):
                check(signals, k, True, 1)

    def test_after_reduction_use_identical_learning_draws(self):
        signals = [
            "Z,17,0,512,300000,50000,1,40000,3000",
            "Y,17,0,512,dip,3000,2500,0,0,1500",
            "O,1,17,0,N,T,B,1500,512",
            "O,1,30,0,S,T,P,400,512,519,17,25,7550,1,2",
        ]
        row = check(signals, {(0, 512): 300000}, True, 1)[1, 0, 512]
        self.assertEqual(row["limited"], 300)
        self.assertEqual(row["over"], 100)
        self.assertEqual(row["changed"], 1)
        self.assertEqual(row["affected_fills"], 400)

    def test_more_room_does_not_imply_extra_fills(self):
        signals = [
            "Z,17,0,512,300000,50000,1,40000,3000",
            "O,1,17,0,N,T,B,3000,512",
            "O,1,30,0,S,T,P,400,512,519,17,25,7550,1,2",
        ]
        row = check(signals, {(0, 512): 300000}, False, 1)[1, 0, 512]
        self.assertEqual(row["limited"], 500)
        self.assertEqual(row["over"], 0)
        self.assertEqual(row["affected_fills"], 400)
