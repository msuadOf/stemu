"""校验每次报价评估与独立的完成事件。"""
import unittest
from why import collect


class TestWhy(unittest.TestCase):
    def test_separate(self):
        result = collect(['Q,16,511,0,Buy,AdverseSelection','Q,76,511,0,Buy,InFlight',
                          'Q,77,511,0,Buy,SubmitPassive','F,77,511,0,Buy,Completed'])
        self.assertEqual(result['first',0,'AdverseSelection'], 1)
        self.assertEqual(result['second',0,'InFlight'], 1)
        self.assertEqual(result['second',0,'SubmitPassive'], 1)
        self.assertEqual(result['second',0,'Completed'], 1)

    def test_invalid(self):
        for rows in [['Q,16,511,0,Buy,InFlight']*2,['Q,1,511,0,Buy,Completed'],
                     ['Q,16,511,0,Buy,Bogus'],['fatal error']]:
            with self.assertRaises(ValueError):
                collect(rows)
