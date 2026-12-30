"""拒绝混组、写入旧目录或让诊断代码放到主线。"""

import os
from pathlib import Path
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent


class LaunchTest(unittest.TestCase):
    def launch(self, base, script, *args):
        command = ["bash", str(HERE / script), *args]
        return subprocess.run(
            command,
            capture_output=True,
            text=True,
            timeout=3,
            cwd=base,
            env={
                **os.environ,
                "R": str(base),
                "H": str(HERE.parent),
                "PROBE": "/invalid",
            },
        )

    def test_group(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn(
                "未定义", self.launch(d, "launch.sh", "matrix", "mistyped").stderr
            )
            self.assertFalse(list(Path(d).iterdir()))

    def test_build_protection(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn("独立工作树", self.launch(d, "build.sh", "second").stderr)
            self.assertFalse(list(Path(d).iterdir()))

    def test_cannot_run_wrong_probe(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn("探针", self.launch(d, "launch.sh", "roster", "cross").stderr)
            self.assertFalse(list(Path(d).iterdir()))

    def test_edge_only_isolated(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn("edge-probe-src", self.launch(d, "build.sh", "edge").stderr)
            self.assertFalse(list(Path(d).iterdir()))

    def test_no_partial_edge_matrix(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn("缺少端点", self.launch(d, "endpoint.sh").stderr)
            self.assertFalse(list(Path(d).iterdir()))

    def test_repeat_ask_only_isolated(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertIn("ask-probe-src", self.launch(d, "build.sh", "ask").stderr)
            self.assertFalse(list(Path(d).iterdir()))
