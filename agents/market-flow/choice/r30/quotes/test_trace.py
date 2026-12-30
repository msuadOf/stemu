"""只读研究插桩不得额外抽样或替换真实条件。"""

import unittest
from pathlib import Path


class Trace(unittest.TestCase):
    def setUp(self):
        self.patch = Path(__file__).with_name("trace.patch").read_text()

    def test_observation_only(self):
        for line in self.patch.splitlines():
            if line.startswith("-") and not line.startswith("---"):
                self.fail(f"插桩不应移除既有逻辑 {line}")
            if line.startswith("+"):
                self.assertNotIn("next_f64()", line)

    def test_all_decisions(self):
        for key in (
            "C30T",
            "C30E",
            "C30N",
            "C30A",
            "C30P",
            "C30R",
            "C30O",
            "R30_DETAIL",
        ):
            self.assertIn(key, self.patch)
