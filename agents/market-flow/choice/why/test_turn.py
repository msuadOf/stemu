import unittest
from turn import timing


class Timing(unittest.TestCase):
    def test_sell_plan_before_last_buy_does_not_count(self):
        row = timing([(20,'SellPlan'),(29,'SubmitPassive'),(52,'NoPlan'),(76,'SellPlan')])
        self.assertEqual(row, (29,76,1))

    def test_completion_is_not_a_review(self):
        self.assertEqual(timing([(30,'SubmitCross'),(35,'SellPlan'),(81,'SellCompleted'),
                                 (78,'SellPlan')]), (30,35,0))
        self.assertIsNone(timing([(30,'SubmitCross'),(77,'NoPlan'),(85,'SellPlan')]))

    def test_observations(self):
        from turn import HERE, csv
        from statistics import median
        with (HERE/'turn.csv').open() as f:
            rows = [r for r in csv.DictReader(f) if r['group']=='loss_stop']
        self.assertEqual(len(rows),75)
        self.assertEqual(sum(int(r['first_sell_plan'])<=75 for r in rows),74)
        self.assertEqual(sum(int(r['second_sell_qty'])>0 for r in rows),6)
        self.assertEqual(median(int(r['first_sell_plan'])-int(r['last_buy']) for r in rows),4)
        self.assertEqual({int(r['account']) for r in rows}, {505,510,515,520,525})
