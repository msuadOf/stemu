import subprocess
import tempfile
import unittest
from pathlib import Path


class Prepare(unittest.TestCase):
    def test_only_four_branches(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "group.rs"
            lines = [
                '  if gap { eprintln!("TO34,{tick},{stock_idx},{who},'
                + branch
                + ',sample"); }\n'
                for branch in ("rise", "dip", "ask", "bid")
            ]
            rest = ['  if gap { eprintln!("TD34,{tick}"); }\n']
            path.write_text("".join(lines[:3] + rest))
            cmd = ["bash", str(Path(__file__).parent / "prepare.sh"), str(path)]
            self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
            self.assertEqual(path.read_text(), "".join(lines[:3] + rest))
            path.write_text("".join(lines + rest))
            subprocess.run(cmd, check=True)
            self.assertEqual(
                path.read_text(),
                "".join([line.replace("if gap {", "{") for line in lines] + rest),
            )
            self.assertNotEqual(subprocess.run(cmd, capture_output=True).returncode, 0)
