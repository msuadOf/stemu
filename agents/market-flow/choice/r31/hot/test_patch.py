"""只读探针不得改写原判定、撮合和随机流。"""

from pathlib import Path
import subprocess
import unittest


class TraceTests(unittest.TestCase):
    def test_patch(self):
        patch = Path(__file__).with_name("hot.patch")
        body = patch.read_text()
        targets = [r for r in body.splitlines() if r.startswith("+++ b/")]
        self.assertEqual(targets, ["+++ b/packages/engine/src/runtime/group/round.rs"])
        self.assertFalse(
            any(
                r.startswith("-") and not r.startswith("--- ")
                for r in body.splitlines()
            )
        )
        for k in (
            "H31,",
            "HO31,",
            "HP31,",
            "HR31,",
            "pending_sell_qty",
            "frozen_today",
            "depth_asks",
            "volume_confirmation",
            "order_size",
        ):
            self.assertIn(k, body)
        self.assertNotIn("rng.", body)
        subprocess.run(
            ["git", "apply", "--check", str(patch)],
            cwd=patch.resolve().parents[5],
            check=True,
        )
