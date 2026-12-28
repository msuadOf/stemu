"""使用逐笔分表、撤单记录和日线重建实验结果。"""
import csv
import gzip
import io
import unittest
from report import HERE, VERSIONS, results, write, summary, combined, flow


class Archive(unittest.TestCase):
    def test_days(self):
        with gzip.open(HERE / 'daily.csv.gz', 'rt') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual({r['group'] for r in rows}, {'original', 'hold', 'multi'})
        for group in ('original', 'hold', 'multi'):
            expected = {'coord', 'rqboth', 'rqrestore'} if group == 'multi' else set(VERSIONS)
            self.assertEqual(expected, {r['variant'] for r in rows if r['group'] == group})
        for key, func in (('combined', combined), ('comparison', summary)):
            out = io.StringIO()
            write(out, list(func(rows)))
            self.assertEqual(out.getvalue(), (HERE / (key + '.csv')).read_text())

    def test_observations(self):
        out = io.StringIO()
        write(out, list(results()))
        self.assertEqual(out.getvalue(), (HERE / 'intraday.csv').read_text())

    def test_cancellations(self):
        for name in VERSIONS:
            root = HERE / 'flow' / name if name == 'coord' else HERE / name / 'flow'
            with gzip.open(root / 'events.csv.gz', 'rt') as f:
                rows = list(csv.DictReader(f))
            with (root / 'summary.csv').open() as f:
                data = list(csv.DictReader(f))
            for row in data:
                seed = row.pop('seed')
                sample = rows if seed == 'all' else [r for r in rows if r['seed'] == seed]
                self.assertEqual(row, {k:str(v) for k,v in flow.summarize(sample).items()})

    def test_second_group(self):
        for version in ('coord', 'rqanchor', 'rqfull'):
            folder = HERE / version / 'verify'
            with (folder / 'width.csv').open() as f:
                days = list(csv.DictReader(f))
            self.assertEqual(len(days), 875)
            self.assertEqual(len({(r['seed'],r['date'],r['code']) for r in days}), 875)
            self.assertEqual({int(r['seed']) for r in days}, set(range(1001,1008)))
            with gzip.open(folder / 'events.csv.gz', 'rt') as f:
                events = list(csv.DictReader(f))
            with (folder / 'summary.csv').open() as f:
                total, = [r for r in csv.DictReader(f) if r['seed'] == 'all']
            total.pop('seed')
            self.assertEqual(total, {k:str(v) for k,v in flow.summarize(events).items()})
            with (folder / 'conflicts.csv').open() as f:
                rows = list(csv.DictReader(f))
            self.assertEqual({int(r['seed']) for r in rows}, set(range(1001,1008)))
            if version == 'rqfull':
                self.assertEqual(sum(int(r['qty']) for r in rows if r['phase'] == 'all'), 54000)
                self.assertEqual(sum(int(r['qty']) for r in rows if r['roles'] == 'other'), 54000)
                self.assertFalse(any('t' in r['roles'].split('_') for r in rows))
            else:
                self.assertTrue(all(int(r['qty']) == 0 for r in rows))

    def test_cohorts(self):
        from cohorts import all_rows
        out = io.StringIO()
        write(out, list(all_rows()))
        self.assertEqual(out.getvalue(), (HERE / 'cohorts.csv').read_text())
