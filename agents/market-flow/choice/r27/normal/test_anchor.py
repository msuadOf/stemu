import unittest
from normal import anchor


class Anchor(unittest.TestCase):
    def test_existing_trace_is_not_a_decision(self):
        self.assertFalse(anchor(["Z,16,0,290,291,1", "Z,S," + ",".join(["0"] * 19)]))

    def test_larger_portfolio_and_smaller_portfolio(self):
        result = anchor(
            [
                "Z,271,0,512,100000,300000,1,40000,1000",
                "Z,272,0,512,100000,20000,1,40000,1000",
                "Z,273,0,512,100000,300000,1,500,1000",
                "Z,274,0,512,100000,100000,1,0,1000",
            ]
        )
        x = result["000812", 2]
        self.assertEqual(
            (x["down"], x["up"], x["same"], x["observations"]), (1, 1, 2, 4)
        )
        self.assertEqual(
            (x["held_qty"], x["opening_qty"], x["added"], x["removed"]),
            (3700, 2500, 800, 2000),
        )

    def test_zero_opening_and_lot_clamp(self):
        x = anchor(["Z,271,0,512,0,19999,1,40000,0"])["000812", 2]
        self.assertEqual((x["opening_qty"], x["held_qty"], x["same"]), (100, 100, 1))

    def test_reject_wrong_or_duplicate_trace(self):
        good = "Z,271,0,512,100000,300000,1,40000,1000"
        for case in [
            [good, good],
            [good[:-1]],
            [good.replace("40000", "39999")],
            [good.replace("271", "16"), good.replace("100000", "100005")],
            [good.replace("271", "6376")],
            [good.replace("512", "111")],
            [good.replace(",1,40000", ",nan,40000")],
        ]:
            with self.assertRaises(ValueError):
                anchor(case)

    def test_full_probe_needs_original_balances(self):
        trace = "Z,271,0,512,100000,300000,1,40000,1000"
        opening = [f"J27,{o},{i},100000" for o in range(501, 526) for i in range(5)]
        for lines in (
            opening[:-1] + [trace],
            opening + [opening[0]],
            opening + [trace.replace("100000", "100001")],
        ):
            with self.assertRaises(ValueError):
                anchor(lines, full=True)
        self.assertEqual(
            anchor(opening + [trace], full=True)["000812", 2]["removed"], 2000
        )
