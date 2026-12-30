"""检验金额和股数不能混用，申报、实成和余额要分别核对。"""

import unittest
from inventory import Ledger, check_size


class InventoryTest(unittest.TestCase):
    def setUp(self):
        self.book = Ledger({(1, 501): 10000})

    def test_partial_and_termination(self):
        self.book.event("K28,1,19,1,501,N,T,B,800,8")
        self.book.event("K28,1,19,1,501,F,T,B,250,8")
        self.book.event("K28,1,20,1,501,C,T,B,550,8")
        self.assertEqual(
            self.book.check("W28,21,1,501,dip,100,10000,10250,250,0,900,700"), 700
        )
        self.book.end()

    def test_reject_reusing_reservation(self):
        self.book.event("K28,1,19,1,501,N,T,B,800,8")
        with self.assertRaises(ValueError):
            self.book.event("K28,1,20,1,501,C,T,B,800,9")
        with self.assertRaises(ValueError):
            self.book.end()

    def test_reject_fictitious_credit(self):
        self.book.event("K28,1,19,1,501,F,T,S,300,8")
        with self.assertRaises(ValueError):
            self.book.check("W28,20,1,501,narrow,100,10000,9700,0,0,1300,1300")

    def test_reject_partial_termination(self):
        self.book.event("K28,1,19,1,501,N,T,B,800,8")
        with self.assertRaises(ValueError):
            self.book.event("K28,1,21,1,501,C,T,B,600,8")

    def test_shadow_and_live(self):
        self.assertEqual(
            check_size(20000, 10000, 20000, 1, 40000, 100), (200, 100, 100, 200)
        )
        self.assertEqual(
            check_size(10000, 20000, 20000, 1, 40000, 100), (100, 200, 100, 100)
        )
        with self.assertRaises(ValueError):
            check_size(20000, 10000, 20000, 1, 40000, 200)
