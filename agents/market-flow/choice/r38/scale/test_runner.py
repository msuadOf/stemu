import os
import subprocess
import tempfile
import unittest
from pathlib import Path


class RunnerTest(unittest.TestCase):
    def test_sample_is_pairwise_isolated(self):
        with tempfile.TemporaryDirectory() as location:
            p = Path(location)
            (p / "lab").mkdir()
            (p / "run").mkdir()
            (p / "lab/config.sh").write_text(
                'test "$1" = combo || exit 1\nexport R38_RETAIL=500 R38_FLOAT=small\n'
            )
            runner = p / "run/scale"
            runner.write_text('#!/bin/bash\necho "$R20 $R38_RETAIL $R38_FLOAT $1 $2"\n')
            runner.chmod(0o700)
            for command, n in [("trial", 4), ("core", 18), ("web", 12)]:
                result = subprocess.run(
                    ["bash", Path(__file__).with_name("run.sh"), command],
                    env={**os.environ, "H": location, "R": location},
                    capture_output=True,
                    timeout=3,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                rows = [
                    f.read_text().split()
                    for f in (p / "ladder" / command).rglob("*.csv")
                ]
                arms = ["16", "316"]
                seeds = ["536622037", "1397048164", "1280031652"]
                groups = [("500", "small"), ("2000", "small"), ("5000", "small")]
                if command == "trial":
                    arms = arms[:1]
                    seeds = seeds[:1]
                    groups.append(("20000", "small"))
                elif command == "web":
                    groups = [("20000", "small"), ("20000", "web")]
                expected = {
                    (arm, count, size, seed, "3" if command == "core" else "1")
                    for arm in arms
                    for count, size in groups
                    for seed in seeds
                }
                self.assertEqual(len(rows), n)
                self.assertEqual({tuple(r) for r in rows}, expected)
