import csv
import gzip
import io
import unittest
from compare_choice import HERE, windows, compare


class Archive(unittest.TestCase):
    def test_daily(self):
        with gzip.open(HERE/'daily.csv.gz','rt') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual({r['variant'] for r in rows}, {'rqfull','rebid','sellsize'})
        for name, fn in [('combined',windows.combined),('comparison',windows.summary),('pairs',compare)]:
            out = io.StringIO()
            windows.write(out,list(fn(rows)))
            self.assertEqual(out.getvalue(), (HERE/f'{name}.csv').read_text())
