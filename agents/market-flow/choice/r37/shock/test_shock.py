"""边界来自 R36 的 2001 原价第 2 日，同时覆盖单边盘口和送达反转。"""

import unittest
from shock import attribution, floor, parse, summarize


class Tests(unittest.TestCase):
    def test_steps(self):
        self.assertEqual(floor(2867, 3227, 3208, 0.4), 3204)
        self.assertEqual(floor(2867, 3227, 0, 0.4), 3223)
        self.assertEqual(floor(3207, 3227, 3208, 0.4), 3207)
        self.assertEqual(floor(3227, 3226, 3228, 0.4), 3227)
        self.assertEqual(floor(28670, 32270, 32080, 1), 32032)
        with self.assertRaises(ValueError):
            floor(3210, 0, 0, 0.4)

    def test_old_adapt(self):
        row = parse("R31,329,230,Noise,2,Reduce,PositionRisk,-19300,2,Reduce,PositionRisk,-19300,-19300,2867,3208,265,38499,4131,0,0,0,1,1,3227,1,2867,2867,-3806,0.4")
        snap = 2867,3208,0.16167664670658682,3227,3227
        urge = 0.28788776983180875
        self.assertEqual(attribution('wait_adapt',2001,row,urge,snap), 'extra')
        self.assertEqual(attribution('wait_budget',2001,row._replace(take=0),urge,snap), 'passive')
        with self.assertRaises(ValueError):
            attribution('wait_budget',2001,row,urge,snap)
        self.assertEqual(attribution('wait_budget',2001,row,urge,None), 'unknown')
        self.assertEqual(attribution('wait_budget',2001,row,None,None), 'plain')

    def test_seller_vs_buy_and_gap(self):
        # 相邻成交下跌也可能是买方打到下移后的卖一，不能据此判成主动卖出。
        falls=[dict(side='B',aggressor='R',prior=1000,price=950,kind='later',attribution='other'),
               dict(side='S',aggressor='R',prior=1001,price=951,kind='sweep',attribution='extra')]
        n=summarize(falls)
        self.assertEqual((n['sell_R'],n['down500'],n['buy'],n['extra'],n['sweep']), (1,1,1,1,1))
