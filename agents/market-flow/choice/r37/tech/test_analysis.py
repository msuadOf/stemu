import unittest
from analysis import Panels, replay


class TechnicalTests(unittest.TestCase):
    def test_no_split_when_only_score_magnitude_changes(self):
        panel = Panels()
        panel.add("T37,120,1,0,DipBuyer,1200,1700,-1700")
        panel.add("T37,120,2,0,DipBuyer,1400,1500,-1650")
        panel.add("T37,120,3,1,DipBuyer,900,1100,1000")
        result = panel.count()
        self.assertEqual(
            (result["eligible"], result["diverse"], result["split"]), (1, 1, 0)
        )
        panel.add("T37,120,4,0,Momentum,4500,1500,2400")
        self.assertEqual(panel.count()["split"], 1)
        self.assertEqual(panel.count()["within_split"], 0)
        panel.add("T37,120,5,0,DipBuyer,1800,900,1000")
        self.assertEqual(panel.count()["within_split"], 1)
        self.assertEqual(panel.count()["within_eligible"], 1)
        self.assertEqual(panel.count()["within_mixed"], 1)

    def test_single_tick_single_account_and_fixed_profile(self):
        panel = Panels()
        row = "T37,120,1,0,DipBuyer,1000,1500,-1500"
        panel.add(row)
        with self.assertRaises(ValueError):
            panel.add(row)
        with self.assertRaises(ValueError):
            panel.add("T37,180,1,0,DipBuyer,1500,1500,-1500")
        self.assertEqual(panel.count()["eligible"], 0)

    def test_original_case(self):
        rows = replay()
        self.assertEqual(len(rows), 21)
        self.assertEqual(len(set(row["owner"] for row in rows)), 13)
        self.assertTrue(all(-4500 <= r["new_technical"] <= -2900 for r in rows))
        self.assertTrue(any(r["new_technical"] != -3380 for r in rows))
        for r in rows:
            if r["trend_weight"] > r["tech_weight"]:
                self.assertGreater(r["style_technical"], r["new_technical"])
            else:
                self.assertEqual(r["style_technical"], r["new_technical"])


if __name__ == "__main__":
    unittest.main()
