import unittest
from audit import audit


def decision(t, old, action, delta, score=-900):
    return f"R31,{t},2,DipBuyer,0,{old},PositionRisk,100,0,{action},PositionRisk,{delta},{delta},10,20,1,100,20,0,0,0,{int(delta != 0)},0,0,0,0,0,{score},0.5"


BUY = decision(16, "Add", "Add", 100)
TRADE = "O,1,16,0,B,R,P,100,2,509,16,12,1000,7,3"
REVIEW = "I37,18,2,0,16,1,1,1000,1000,0,1"
HOLD = decision(18, "Reduce", "Hold", 0)


class Audit(unittest.TestCase):
    def test_hold(self):
        row = audit([BUY, TRADE, REVIEW, HOLD])
        self.assertEqual(row["held"], 1)
        self.assertEqual(row["eligible"], 1)

    def test_maker_or_wrong_buyer(self):
        for event in (
            "",
            TRADE.replace(",B,", ",S,"),
            TRADE.replace(",2,509", ",3,509"),
        ):
            with self.assertRaises(ValueError):
                audit([BUY, event, REVIEW, HOLD])

    def test_new_negative(self):
        with self.assertRaises(ValueError):
            audit([BUY, TRADE, REVIEW, decision(18, "Reduce", "Hold", 0, -1200)])

    def test_evidence(self):
        stress = REVIEW.replace("1000,0,1", "1000,1,0")
        row = audit([BUY, TRADE, stress, decision(18, "Reduce", "Reduce", -100)])
        self.assertEqual(row["stress"], 1)
        self.assertEqual(row["held"], 0)

    def test_replaced(self):
        with self.assertRaises(ValueError):
            audit(
                [
                    BUY,
                    TRADE,
                    TRADE.replace("1,16", "1,17").replace(",16,12", ",17,12"),
                    REVIEW,
                    HOLD,
                ]
            )

    def test_sold(self):
        with self.assertRaises(ValueError):
            audit([BUY, TRADE, "O,1,17,0,S,P,R,100,509,2,16,17,1001,3,8", REVIEW, HOLD])

    def test_missing_journal(self):
        with self.assertRaises(ValueError):
            audit([BUY, TRADE, HOLD])

    def test_partial_fills(self):
        row = audit([BUY, TRADE.replace("1000", "999"), TRADE, REVIEW, HOLD])
        self.assertEqual(row["held"], 1)

    def test_next_day(self):
        with self.assertRaises(ValueError):
            audit(
                [
                    BUY,
                    TRADE,
                    REVIEW.replace("I37,18", "I37,271"),
                    decision(271, "Reduce", "Hold", 0),
                ]
            )
