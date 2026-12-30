"""检查成对价档、开关隔离、已有结果保护和失败退出。"""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("batch.sh")


class BatchTests(unittest.TestCase):
    def run_one(
        self,
        variant,
        body='echo "$R20,$R32_KEEP,$R32_EXIT,$R32_HOT,$R33_TRIM,$R33_STALE,$R33_RETAIL,$R33_HOT,$R34_RETAIL,$R34_INST,$R34_HOT,$R31_RETAIL,$R34_GAP,$R34_PRICE,$R31_INST,$R30_TREND,$1,$2"',
    ):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "run").mkdir()
            probe = root / "run/probe"
            probe.write_text("#!/bin/bash\n" + body + "\n")
            probe.chmod(0o700)

            def run():
                return subprocess.run(
                    ["bash", str(SCRIPT), variant],
                    env=dict(
                        os.environ,
                        R=tmp,
                        R32_KEEP="bad",
                        R34_GAP="bad",
                        R34_PRICE="bad",
                        R34_RETAIL="bad",
                        R34_INST="bad",
                        R34_HOT="bad",
                        R33_TRIM="bad",
                        R33_STALE="bad",
                        R33_RETAIL="bad",
                        R33_HOT="bad",
                        R32_EXIT="bad",
                        R32_HOT="bad",
                        R31_RETAIL="bad",
                        R31_INST="bad",
                        R30_TREND="bad",
                    ),
                    capture_output=True,
                )

            first = run()
            data = [file.read_text().strip() for file in root.glob("*/*/*.csv")]
            self.assertNotEqual(run().returncode, 0)
            return first.returncode, data

    def test_matrix(self):
        for name, state in [
            ("base", "0,0,0,0,0,0,0,0,0,0,main"),
            ("roster", "0,0,0,0,0,0,0,0,0,0,main"),
            ("keep", "1,0,0,0,0,0,0,0,0,0,main"),
            ("retry", "1,0,0,0,0,0,0,0,0,0,guard"),
            ("plain_retry", "0,0,0,0,0,0,0,0,0,0,main"),
            ("combo", "1,0,0,0,0,0,0,0,0,0,guard"),
            ("exit_fixed", "0,1,0,1,1,0,0,0,0,0,main"),
            ("exit_guard", "0,1,0,1,1,0,0,0,0,0,guard"),
            ("ext_book", "0,0,1,0,0,0,0,0,0,0,main"),
            ("ext_exit", "0,0,1,0,0,0,1,0,0,0,main"),
            ("veto", "1,0,0,0,0,0,0,1,0,0,main"),
            ("memory", "1,0,0,0,0,0,0,2,0,0,main"),
            ("remember", "0,1,0,1,1,0,0,0,1,0,main"),
            ("personal", "0,0,1,0,0,0,1,0,0,1,main"),
        ]:
            code, data = self.run_one(name)
            self.assertEqual(code, 0)
            self.assertCountEqual(
                data,
                [
                    f"{a},{state},{int(name in ('combo', 'exit_fixed', 'retry', 'plain_retry') and a == 316 and s == 2018)},{int(name in ('retry', 'plain_retry'))},main,main,{s},"
                    + ("--roster" if name == "roster" else "25")
                    for a in (16, 316)
                    for s in (7, 13, 89, 503, 2001, 2004, 2018)
                ],
            )

    def test_fail(self):
        self.assertEqual(self.run_one("undefined")[1], [])
        self.assertNotEqual(self.run_one("base", 'test "$1" != "7"')[0], 0)
