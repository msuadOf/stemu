import unittest
from trial import compare


class Trial(unittest.TestCase):
    def test_reject_missing(self):
        with self.assertRaises(ValueError):
            compare([], [])

    def test_data(self):
        import io
        from trial import HERE, read, write
        out = io.StringIO()
        write(out, compare(read(HERE/'plans.csv.gz'),read(HERE/'rebid.csv.gz')))
        self.assertEqual(out.getvalue(),(HERE/'trial.csv').read_text())
