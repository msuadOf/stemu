"""计划样本与独立已归档的连跌窗口核对。"""
import csv
import gzip
import io
import unittest
from report import HERE, summarize, reports, write


class Report(unittest.TestCase):
    def test_pending_vs_switched(self):
        plan = dict(wait='1', active='200', passive='0', auction='0', same='0', delay='3',
                    first_reason='Voluntary', first_filled='0', start='21', first_end='22',
                    first_qty='300', orders='2')
        rows = [plan, dict(plan, active='0', delay='', first_reason='DayEnd', orders='1'),
                dict(plan, active='0', delay='', passive='300', first_filled='300', first_qty='500')]
        r = summarize(rows)
        self.assertEqual((r['wait'],r['switch'],r['unfilled'],r['cancel'],r['day_end']), (3,1,1,2,1))

        self.assertEqual((r['incomplete'], r['incomplete_again'], r['incomplete_switch']), (3,2,1))
        self.assertEqual((r['zero_again'], r['zero_switch']), (1,1))
        self.assertEqual(r['early_cancel'], 2)

    def test_archive(self):
        with gzip.open(HERE/'plans.csv.gz', 'rt') as f:
            out = io.StringIO()
            write(out,list(reports(list(csv.DictReader(f)))))
        self.assertEqual(out.getvalue(), (HERE/'summary.csv').read_text())
