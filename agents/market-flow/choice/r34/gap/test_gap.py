"""两类间断只计连续竞价。决定愿不愿意跨价和送达时能否成交分开。"""
from pathlib import Path
import unittest

class GapCase(unittest.TestCase):
    def test_probes(self):
        lines = Path(__file__).with_name("gap.patch").read_text().splitlines()
        edits = [s for s in lines if s.startswith(("+","-")) and s[1] not in "+-"]
        self.assertTrue(all(s.startswith("+") and "qrng." not in s for s in edits))
        self.assertEqual(sum("T34," in s for s in edits), 1)
        self.assertEqual(sum("TD34," in s for s in edits), 1)
        self.assertEqual(sum("TO34," in s for s in edits), 4)
        self.assertEqual(sum("skip(" in s for s in edits), 18)
