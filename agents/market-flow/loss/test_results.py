"""按固定交易日复算候选机制的变化，避免只比较变化后的样本。"""
import csv
import gzip
import io
import unittest
from report import HERE, VERSIONS, paired, intraday, split, dip, windows


class Results(unittest.TestCase):
    def test_selection(self):
        base = [('1', '0'), ('1', '1'), ('0', '0')]
        new = [('1', '1'), ('0', '0'), ('1', '0')]
        self.assertEqual(paired(base, new), (1, 1, 0, 1, 1))
        with self.assertRaises(ValueError):
            paired(base, new[:-1])

    def test_archive(self):
        with gzip.open(HERE / 'daily.csv.gz', 'rt') as f:
            rows = list(csv.DictReader(f))
        self.assertEqual({r['variant'] for r in rows}, set(VERSIONS))
        for name, fn in [('comparison', windows.summary), ('combined', windows.combined),
                         ('intraday', intraday)]:
            out = io.StringIO()
            windows.write(out, list(fn(rows)))
            self.assertEqual(out.getvalue(), (HERE / f'{name}.csv').read_text())

    def test_ledgers(self):
        for version in VERSIONS:
            folder = HERE / 'ledger' / version
            with gzip.open(folder / 'accounts.csv.gz', 'rt') as f:
                out = io.StringIO()
                split.write(out, split.summary(csv.DictReader(f)))
            self.assertEqual(out.getvalue(), (folder / 'summary.csv').read_text())
            folder = HERE / 'dip' / version
            self.assertEqual(dip.report(folder), (folder / 'summary.csv').read_text())

    def test_prior_buy_required(self):
        from report import continuation
        def record(pnl, first, second):
            return dict(seed='7', t_early_net='100', t_early_pnl=str(pnl),
                        p_first_buy=str(first), p_next_buy=str(second))
        rows = [record(-1, 0, 100), record(-1, 100, 0), record(1, 100, 100),
                record(0, 100, 100)]
        self.assertEqual(list(continuation(rows)), [
            dict(seed='7', loss=1, loss_again=0, gain=1, gain_again=1),
            dict(seed='all', loss=1, loss_again=0, gain=1, gain_again=1)])

    def test_continuation(self):
        from report import continuation
        with gzip.open(HERE / 'ledger/rqfull/accounts.csv.gz', 'rt') as f:
            out = io.StringIO()
            windows.write(out, list(continuation(csv.DictReader(f))))
        self.assertEqual(out.getvalue(), (HERE / 'continuation.csv').read_text())
