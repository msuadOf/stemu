"""分账结果与独立上一轮做 T 账、汇总及交易日完整性核对。"""
import csv
import gzip
import io
from pathlib import Path
import unittest
from split import KEYS, SEEDS, summary, write

HERE = Path(__file__).resolve().parent


def read(path):
    with gzip.open(path / 'accounts.csv.gz', 'rt') as f:
        rows = list(csv.DictReader(f))
    index = {tuple(r[k] for k in ('seed', 'date', 'code', 'account')):r for r in rows}
    if len(rows) != len(index):
        raise ValueError('账户证券日重复')
    return index


class Archive(unittest.TestCase):
    def test_archived_baseline(self):
        days = read(HERE / 'rqfull')
        previous = read(HERE.parents[1] / 'requote' / 'rqfull')
        self.assertEqual({int(k[0]) for k in days}, SEEDS)
        self.assertEqual(len({k[:3] for k in days}), 875)
        self.assertLessEqual(set(previous), set(days))
        for key,r in days.items():
            for k in KEYS:
                t = int(r['t_'+k])
                self.assertEqual(t + int(r['p_'+k]), int(r[k]))
                self.assertEqual(t, int(previous[key][k]) if key in previous else 0)
        out = io.StringIO()
        write(out, summary(days.values()))
        self.assertEqual(out.getvalue(), (HERE / 'rqfull' / 'summary.csv').read_text())
