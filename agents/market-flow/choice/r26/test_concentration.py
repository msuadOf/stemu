import unittest
from concentration import orders


class Concentration(unittest.TestCase):
    def test_passive_split_and_other_owners(self):
        data = [
            "O,26,16,0,N,T,B,100,512",
            "O,26,18,0,S,T,R,20,512,101,16,18,3190,1,2",
            "O,26,22,0,S,T,R,40,512,108,16,22,3190,1,3",
            "O,26,22,0,N,T,B,200,513",
            "O,26,23,0,B,T,P,100,513,519,22,23,3190,4,5",
            "O,26,24,0,N,P,B,200,512",
            "O,26,24,1,N,T,B,200,512",
        ]
        r = orders(data)
        self.assertEqual(r[26, 512]["filled"], 60)
        self.assertEqual(r[26, 512]["tickets"], 1)
        self.assertEqual(r[26, 512]["accepted"], 100)
        self.assertEqual(r[26, 513]["active"], 100)
        with self.assertRaises(ValueError):
            orders(data[1:])
        with self.assertRaises(ValueError):
            orders(data + [data[2], data[2]])

    def test_auction_is_neither_active_nor_passive(self):
        r = orders(
            [
                "O,26,252,0,N,T,B,100,512",
                "O,26,255,0,A,T,P,100,512,510,252,254,7512,1,2",
            ]
        )
        self.assertEqual(r[26, 512]["active"], 0)
        self.assertEqual(r[26, 512]["auction"], 100)
