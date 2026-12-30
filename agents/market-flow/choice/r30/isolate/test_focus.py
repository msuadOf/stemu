"""单次复核只选基线同一股票当日首个合格机会，未命中时不得选别股。"""

import unittest
from focus import decide, patch, prefix


class FocusTests(unittest.TestCase):
    def test_first_same_stock(self):
        rows = [
            "CR30,2566,4,505,4,77,Buy,100,101,500,800,600,101,2010,0",
            "CR30,2568,3,515,1,67,Sell,201,200,200,500,600,192,-110,0",
            "CR30,2568,3,525,9,40,Sell,201,200,200,500,600,200,-100,0",
        ]
        rec = decide(rows, 11)
        self.assertEqual(
            (rec["tick"], rec["order"], rec["account"]), (18, 3 * 2**32 + 40, 525)
        )
        self.assertIsNone(decide(rows, 10))

    def test_invalid(self):
        for x in [1, 2]:
            with self.assertRaises(ValueError):
                decide(
                    [f"CR30,2568,3,525,9,40,Sell,201,200,200,500,600,200,-100,{x}"], 11
                )

    def test_bound(self):
        self.assertTrue(prefix("O,4,16,3,N,T,B,100,503", 4, 17))
        self.assertFalse(prefix("O,4,17,3,N,T,B,100,503", 4, 17))
        self.assertTrue(prefix("L,3,505,3,0,100,20000,10", 4, 17))
        self.assertFalse(prefix("L,4,505,3,0,100,20000,10", 4, 17))

    def test_stale_context(self):
        with self.assertRaises(ValueError):
            patch("if reconsider::enabled() {")

    def test_desk_facts_follow_original_ticket(self):
        from focus import receipt_prefix

        lines = [
            "I,1,600101,3,Inst,501",
            "N30,270,12884901889,Continuous,Fixed(105),Sell,500,103,105",
            "K30,12884901889,105,90,110",
            "F30,2,15,数据",
            "N30,271,12884901890,Continuous,Fixed(102),Sell,500,103,105",
            "J30,12884901890,PhaseRejected",
            "F30,2,16,数据",
            "I,2,600101,3,Inst,501",
        ]
        self.assertEqual(list(receipt_prefix(lines, 2, 16)), lines[:4])
        self.assertEqual(list(receipt_prefix(lines, 2, 17)), lines[:-1])

    def test_missing_replies_raise(self):
        from focus import receipt_prefix

        for lines in [
            ["N30,4,44,input"],
            ["K30,44,105,90,110"],
            ["N30,4,44,input", "J30,43,PhaseRejected"],
        ]:
            with self.assertRaises(ValueError):
                list(receipt_prefix(lines, 1, 20))
