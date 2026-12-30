"""锁定每一对干预只变指定开关，核对种子及价格配置。"""

import os
import subprocess
import unittest
import tempfile
from pathlib import Path


class Matrix(unittest.TestCase):
    def test_switches(self):
        normal = "main 0 0 0 0 1 0 0 1 0 0 1"
        both = "guard 1 1 1 1 10 1 0 1 0 0 1"
        opened = both.replace("10 1", "10 0")
        bp = "guard 1 1 1 0 1 0 0 1 0 0 1"
        inst = "main 0 0 0 0 1 0 1 0 1 1 0"
        names = "R31_RETAIL R34_PRICE R35_RETAIL R35_T R35_DENSITY R35_UNIT R35_CAGE R34_INST R34_HOT R33_TRIM R33_STALE R32_HOT R36_SCORE R36_FLIP R36_WAIT R36_T R36_HOT R36_INST".split()
        with tempfile.TemporaryDirectory() as d:
            program = Path(d) / "run/probe"
            program.parent.mkdir()
            program.write_text(
                "#!/bin/bash\necho $R20 $1 $2 "
                + " ".join("$" + key for key in names)
                + "\n"
            )
            program.chmod(0o700)

            def run(name):
                return subprocess.run(
                    ["bash", str(Path(__file__).with_name("batch.sh")), name],
                    env={**os.environ, **dict.fromkeys(names, "bad"), "R": d},
                    capture_output=True,
                )

            for name, parent, bits in [
                ("budget_t", both, "004100"),
                ("budget_queue", both, "004200"),
                ("budget_all", both, "014110"),
                ("wait_budget", both, "004000"),
                ("wait_review", both, "002000"),
                ("wait_drop", both, "003000"),
                ("t_queue", both, "000200"),
                ("replica", both, "001000"),
                ("score_base", normal, "100000"),
                ("score_wide", opened, "100000"),
                ("score_cage", both, "100000"),
                ("flip_test", both, "110000"),
                ("flip_open", opened, "110000"),
                ("wait_adapt", both, "001000"),
                ("wait_open", opened, "001000"),
                ("t_adapt", both, "000100"),
                ("t_open", opened, "000100"),
                ("hot_base", normal, "000010"),
                ("hot_bp", bp, "000010"),
                ("hot_test", both, "000010"),
                ("inst_test", inst, "000001"),
                ("pair", both, "011000"),
                ("combined", both, "011110"),
                ("pair_t", both, "011100"),
                ("wait_t", both, "001100"),
            ]:
                result = run(name)
                self.assertEqual(result.returncode, 0, (name, result.stderr))
                self.assertCountEqual(
                    [p.read_text().strip() for p in (Path(d) / name).glob("*/*.csv")],
                    [
                        f"{a} {s} 25 {parent} {' '.join(bits)}"
                        for a in (16, 316)
                        for s in (7, 13, 89, 503, 2001, 2004, 2018)
                    ],
                )
                self.assertNotEqual(run(name).returncode, 0)
            self.assertNotEqual(run("unexpected").returncode, 0)
