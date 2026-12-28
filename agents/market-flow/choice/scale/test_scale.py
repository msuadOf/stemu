"""同一自然交易分钟内的成交只计一次活跃分钟。"""
import unittest
from scale import Minutes, aggregate


class Scale(unittest.TestCase):
    def test_boundaries(self):
        m = Minutes(60)
        for i in range(180):
            m.observe(i in (0,59,120), True)
        self.assertEqual(m.finish(3), dict(active=2, silent_two=1, longest=1))

    def test_one_sided_and_incomplete(self):
        m = Minutes(1)
        for b in (False, True, True):
            m.observe(False, b)
        self.assertEqual(m.finish(3), dict(active=0, silent_two=2, longest=3))
        with self.assertRaises(ValueError):
            m.finish(4)

    def test_missing_samples(self):
        with self.assertRaises(ValueError):
            aggregate([])

    def test_replay(self):
        import csv
        import io
        from scale import HERE, write, large, parse
        def read(name):
            with (HERE / (name + '.csv')).open() as f:
                return list(csv.DictReader(f))
        first = read('first')
        for name, rows in [('clock', aggregate(first)), ('large', large(list(map(parse,read('multi')))))]:
            out = io.StringIO()
            write(out, rows)
            self.assertEqual(out.getvalue(), (HERE / (name + '.csv')).read_text())
        def key(r):
            return r['seed'],r['date'],r['code']
        archived = read('seconds')
        self.assertEqual(len(archived), 71)
        self.assertEqual({key(r):int(r['buy_trades'])+int(r['sell_trades']) for r in first if r['rate']=='60'},
                         {key(r):int(r['trades']) for r in archived if r['code']!='all'})

    def test_silence(self):
        from silence import Gap
        run = Gap()
        for tick in range(1, 6):
            run.step(tick, tick==3, 10 if tick%2 else None, 12, 1, 0, 15, 11)
        self.assertEqual(run.best, dict(start=1,end=2,length=2,both=1,bid_only=0,
                                       ask_only=1,empty=0,buy=2,sell=0,one_cent=0,
                                       at_upper_bid=0,at_upper_last=0))

    def test_quote_is_not_trade(self):
        from silence import Gap
        g = Gap()
        g.step(1, False, 314, None, 1, 0, 314, 312)
        g.step(2, False, 312, 313, 0, 0, 314, 312)
        self.assertEqual((g.best['at_upper_bid'],g.best['at_upper_last'],g.best['one_cent']), (1,0,1))

    def test_silence_archive(self):
        from scale import HERE, csv
        with (HERE/'seconds.csv').open() as f:
            expected = {(r['seed'],r['code']):int(r['max_silence_s']) for r in csv.DictReader(f) if r['code']!='all'}
        with (HERE/'silence.csv').open() as f:
            rows = list(csv.DictReader(f))
        self.assertEqual(len(rows),70)
        for row in rows:
            duration = expected.pop((row['seed'],row['code']))
            self.assertEqual(duration,int(row['end'])-int(row['start'])+1)
            self.assertEqual(duration,sum(int(row[k]) for k in ('both','bid_only','ask_only','empty')))
            self.assertLessEqual(int(row['one_cent']),int(row['both']))
        self.assertFalse(expected)
