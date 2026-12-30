import unittest
from minutes import audit


class Coverage(unittest.TestCase):
    def test_both(self):
        one = "1,d,000812,16,1,2,300,600,1,2,0,200,100"
        no = "1,d,000812,17,1,,0,0,1,2,0,0,0"
        self.assertEqual(audit([one, no], 2), (1, 1))
        with self.assertRaises(ValueError):
            audit([one, one], 2)
        with self.assertRaises(ValueError):
            audit([no.replace(",0,0,1,2,", ",1,0,1,2,")], 1)
