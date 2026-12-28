"""由逐日数据复核分组和合并后的表格。"""
import csv
import gzip
import io
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "research"))
from windows import combined, summary, write


class ArchiveTest(unittest.TestCase):
    def test_paired_samples(self):
        with gzip.open(HERE / "daily.csv.gz", "rt") as stream:
            rows = list(csv.DictReader(stream))
        for filename, calculate in [("comparison.csv", summary), ("combined.csv", combined)]:
            output = io.StringIO()
            result = list(calculate(rows))
            self.assertTrue(result)
            write(output, result)
            self.assertEqual(output.getvalue(), (HERE / filename).read_text())
            self.assertGreaterEqual(len({r["variant"] for r in result}), 2)

    def test_rounds_reconcile_with_tape(self):
        from collections import Counter

        for name in ["rounds.csv", "fretail-rounds.csv", "fbelief-rounds.csv", "fpositive-rounds.csv"]:
            tape = HERE / (name.replace("rounds", "path") if name != "rounds.csv"
                           else "../research/rpair-path.csv")
            totals = Counter()
            with tape.open() as stream:
                for r in csv.DictReader(stream):
                    totals[int(r["seed"]), r["code"]] += int(r["qty"]) - int(r["self_qty"])
            buys, sells, seen = Counter(), Counter(), set()
            with (HERE / name).open() as stream:
                for r in csv.DictReader(stream):
                    key = int(r["seed"]), r["code"]
                    self.assertNotIn((key, r["kind"]), seen)
                    seen.add((key, r["kind"]))
                    buys[key] += int(r["buy"])
                    sells[key] += int(r["sell"])
                    self.assertLessEqual(int(r["dip_same_higher"]) + int(r["dip_later_higher"]),
                                         int(r["dip_buy"]))
                    self.assertLessEqual(int(r["opposed_ticks"]), int(r["order_ticks"]))
            self.assertEqual(len(seen), 105)
            self.assertEqual(buys, totals)
            self.assertEqual(sells, totals)
