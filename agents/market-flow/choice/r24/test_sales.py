"""对照版也输出假设下的选择。检验分数进度、订单归属和影子决策。"""

import unittest
from sales import inspect, classify


class Sales(unittest.TestCase):
    def setUp(self):
        self.rows = [
            "Z,S,271,1,515,7,1000,4000,1000,10,4000,1000,1002,500,2,500,1002,-700,5000,100,0",
            "O,2,16,1,N,P,S,500,515",
            "O,2,17,1,B,R,P,200,72,515,17,16,1002,1000,1001",
        ]

    def test_wait_then_partial(self):
        r = inspect(self.rows, True, [])
        self.assertEqual((r["eligible"], r["posted"], r["passive"]), (1, 1, 200))
        self.assertEqual(r["later"], 1)
        self.assertEqual(r["active"], 0)

    def test_uniform_counterfactual(self):
        self.rows[0] = self.rows[0].replace("500,1002,-700", "500,1000,-700")
        self.rows[2] = "O,2,16,1,S,R,P,500,72,515,15,16,1000,1000,1001"
        r = inspect(self.rows, False, [[(271, 1, 515)]])
        self.assertEqual((r["posted"], r["would_post"], r["active"]), (0, 1, 500))
        self.assertEqual(r["all_defer"], 1)

    def test_malformed_projection(self):
        for bad in [
            self.rows[:1],
            self.rows * 2,
            [
                self.rows[0].replace(",4000,1000,1002", ",3999,1000,1002"),
                *self.rows[1:],
            ],
        ]:
            with self.assertRaises(ValueError):
                inspect(bad, True, [])
        with self.assertRaises(ValueError):
            inspect(self.rows, False, [])

    def test_two_sellers_or_more(self):
        flags = {(0, 0, 1): True, (0, 0, 2): False}
        self.assertEqual(classify([(0, 0, 1), (0, 0, 2)], flags), (1, 1, 0))
        self.assertEqual(classify([(0, 0, 1), (0, 0, 3)], flags), (0, 1, 0))

    def test_quote_loss_and_residual_impact_are_separable(self):
        r = inspect(self.rows, True, [])
        self.assertEqual((r["spread_only"], r["impact_decisive"]), (0, 1))
        wider = (
            self.rows[0].replace("1002", "1004").replace(",500,2,500,", ",500,1,500,")
        )
        r = inspect([wider, self.rows[1]], True, [])
        self.assertEqual((r["spread_only"], r["impact_decisive"]), (1, 0))
        self.assertEqual(r["speed_limited"], 1)
