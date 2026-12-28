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

    def test_unseen_plan(self):
        from why import events
        rows = ['C,76,511,1,All,Review','Q,76,511,0,Sell,InFlight']
        data = list(events(rows))
        self.assertEqual(len(data), 5)
        self.assertIn((76,511,0,'SellPlan'),data)
        self.assertIn((76,511,1,'NoPlan'),data)
        for malformed in [rows[:1],rows[1:],rows+rows,['C,76,511,6,All,Review']]:
            with self.assertRaises(ValueError):
                list(events(malformed))

    def test_ownership(self):
        from report import cohort
        row = {'t_early_net':'100', 't_early_pnl':'-1','p_first_buy':'100','p_next_buy':'0'}
        self.assertEqual(cohort(row),'loss_stop')
        self.assertEqual(cohort(dict(row,p_next_buy='100')),'loss_again')
        self.assertIsNone(cohort(dict(row,p_first_buy='0')))
        self.assertIsNone(cohort(dict(row,t_early_net='0')))

    def test_completion_side(self):
        from why import events
        self.assertEqual(list(events(['F,76,512,1,Sell,Completed'],strict=False)),
                         [(76,512,1,'SellCompleted')])

    def test_archive(self):
        import io
        from why import HERE
        from report import report
        out = io.StringIO()
        report(out)
        self.assertEqual(out.getvalue(), (HERE/'summary.csv').read_text())

    def test_zero_coverage(self):
        from why import HERE
        import csv
        with (HERE/'summary.csv').open() as f:
            table = list(csv.DictReader(f))
        all_rows = [r for r in table if r['group']=='all']
        self.assertEqual(sum(int(r['Completed']) for r in all_rows), 0)
        self.assertEqual(sum(int(r['SellCompleted']) for r in all_rows), 255)
        for row in table:
            if int(row['samples']):
                total = sum(int(v) for k,v in row.items() if k.startswith('only_') or k in ('Mixed','Unobserved'))
                self.assertEqual(int(row['samples']), total)
