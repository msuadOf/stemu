"""两类间断只计连续竞价。决定愿不愿意跨价和送达时能否成交分开。"""

from pathlib import Path
import unittest


class GapCase(unittest.TestCase):
    def test_probes(self):
        lines = Path(__file__).with_name("gap.patch").read_text().splitlines()
        edits = [s for s in lines if s.startswith(("+", "-")) and s[1] not in "+-"]
        self.assertTrue(all(s.startswith("+") and "qrng." not in s for s in edits))
        self.assertEqual(sum("T34," in s for s in edits), 1)
        self.assertEqual(sum("TD34," in s for s in edits), 1)
        self.assertEqual(sum("TO34," in s for s in edits), 4)
        self.assertEqual(sum("skip(" in s for s in edits), 18)

    def test_period(self):
        from gap import periods

        self.assertEqual(len(periods("A")), 602)
        self.assertEqual(len(periods("B")), 1659)
        self.assertNotIn(19 * 255 + 131, periods("A"))
        self.assertIn(19 * 255 + 136, periods("A"))
        self.assertNotIn(11 * 255 + 15, periods("B"))

    def test_cross(self):
        from gap import distance

        self.assertEqual(distance("Buy", 100, 100, 101), 1)
        self.assertEqual(distance("Sell", 100, 100, 101), 0)
        self.assertIsNone(distance("Sell", 100, 0, 101))
        self.assertEqual(distance("Buy", 103, 100, 101), -2)

    def test_t0(self):
        from gap import lane

        self.assertEqual(lane(0, 0, 100, 1000), "quiet")
        self.assertEqual(lane(-40, 0, 100, 1000), "dip")
        self.assertEqual(lane(-40, 35, 100, 1000), "rise")
        self.assertEqual(lane(-40, 35, 0, 1000), "dip")
        self.assertEqual(lane(-40, 0, 100, 0), "quiet")

    def test_refuse_gapped_exec(self):
        from gap import parse
        from tempfile import TemporaryDirectory

        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "t"
            path.with_suffix(".log").write_text(
                'F31,1,16,{"Execution":{"code":2,"qty":"100"}}\n'
            )
            with self.assertRaises(ValueError):
                parse(path, 2, {16})
