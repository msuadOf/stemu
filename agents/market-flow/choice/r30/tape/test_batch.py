"""明细重放不得覆盖已验收的逐笔对照。"""

import tempfile
import unittest
from pathlib import Path

import batch


class BatchTest(unittest.TestCase):
    def test_same_file_only(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "tape.csv"
            batch.publish(path, [dict(tick=5)])
            batch.publish(path, [dict(tick=5)])
            with self.assertRaises(ValueError):
                batch.publish(path, [dict(tick=6)])
            self.assertEqual(path.read_text(), "tick\n5\n")

    def test_partition(self):
        self.assertEqual(batch.matrix_arm("base", 316), 316)
        self.assertEqual(batch.matrix_arm("cross", 16), 17)
        with self.assertRaises(ValueError):
            batch.matrix_arm("cross", 17)
        with self.assertRaises(ValueError):
            batch.matrix_arm("other", 316)

    def test_named_history(self):
        with tempfile.TemporaryDirectory() as d:
            history = Path(d)
            root = history / "astra-r30" / "repeat"
            first, second = batch.compare(root, "original", history)[0]
            self.assertEqual(first, root / "base/arm-16/7")
            self.assertEqual(second, history / "astra-r29/trial/arm-16/7")
            self.assertEqual(
                batch.compare(root, "stress", history)[1][1],
                history / "astra-r28/b/arm-317/2001",
            )

    def test_replay_old_ask(self):
        with tempfile.TemporaryDirectory() as d:
            r = Path(d)
            self.assertEqual(
                batch.reference(r, "ask", 316, 503, r / "history"),
                r / "history/astra-r29/trial/arm-317/503",
            )
            self.assertEqual(
                batch.reference(r, "base", 316, 503, r / "history"),
                r / "base/arm-316/503",
            )
            with self.assertRaises(ValueError):
                batch.reference(r, "ask", 317, 503, r / "history")

    def test_order_publication(self):
        import orders

        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "day.csv"
            orders.write(path, [dict(tick=1)])
            orders.write(path, [dict(tick=1)])
            with self.assertRaises(ValueError):
                orders.write(path, [dict(tick=2)])
            self.assertEqual(path.read_text(), "tick\n1\n")
