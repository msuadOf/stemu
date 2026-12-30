"""交易者是否想跨价、是否能跨价与最终成交分别验证。"""

import unittest
from decisions import t_decision, protected, retail, wire, check_candidate


class DecisionTests(unittest.TestCase):
    def test_before_trade(self):
        sample = "30214 30215 30228 30228 30228 30228 30215 -4 0 0 0 0 100 100 300000".split()
        self.assertEqual(t_decision(sample)["branch"], "flat")
        bad = sample.copy()
        bad[9] = "1"
        with self.assertRaises(ValueError):
            t_decision(bad)
        bad[6] = "30228"
        bad[7] = "0"
        self.assertEqual(t_decision(bad)["branch"], "flat")

    def test_patient(self):
        self.assertEqual(
            protected("PersonalAnalysis", -100, 30214, 30220, 29000), 30219
        )
        self.assertEqual(protected("TakeProfit", -100, 30214, 30220, 30300), 30300)
        self.assertEqual(protected("PersonalAnalysis", 100, 1156, 1154, 1250), 1155)
        self.assertEqual(protected("PositionRisk", -100, 1150, 1154, 1250), 1150)

    def test_retail_outcomes(self):
        order = "Panic Reduce PersonalAnalysis -200 -200 30214 30215 0 0 .21 .32 30216 30214 30215 30267 1".split()
        self.assertEqual(retail(order)["result"], "guard")
        order[7] = "1"
        order[-1] = "0"
        self.assertEqual(retail(order)["result"], "keep")
        order[8] = "1"
        self.assertEqual(retail(order)["result"], "cancel")
        order[-1] = "1"
        with self.assertRaises(ValueError):
            retail(order)

    def test_full_order_id(self):
        self.assertEqual(wire(3, 127), 12884902015)
        with self.assertRaises(ValueError):
            wire(3, 12884902015)

    def test_cancel_decision(self):
        row = "3 515 31 7493 Sell 30215 30214 3400 7900 5700 27205 -5132 1".split()
        self.assertEqual(check_candidate(row)["order"], 12884909381)
        for idx, value in [
            (10, "30215"),
            (11, "0"),
            (9, "3400"),
            (8, "500"),
            (6, "30213"),
        ]:
            variant = row.copy()
            variant[idx] = value
            with self.assertRaises(ValueError):
                check_candidate(variant)
