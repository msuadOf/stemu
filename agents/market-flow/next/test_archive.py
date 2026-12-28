"""归档必须拒绝被截断或运行报错的输入。"""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from archive import collect, micro
from compare import parse


class TestArchive(unittest.TestCase):
    def test_rejects_process_error_before_reading_data(self):
        with TemporaryDirectory() as root:
            folder = Path(root) / "test-train"
            folder.mkdir()
            (folder / "42.err").write_text("执行失败")
            with self.assertRaisesRegex(ValueError, "42.err"):
                collect([folder])

    def test_numeric_zero_survives_a_second_parse(self):
        row = parse(dict(upper_qty="0", after_low=""))
        self.assertEqual(parse(row), dict(upper_qty=0, after_low=None))

    def test_empty_or_short_daily_output(self):
        with self.assertRaises(ValueError):
            micro([])

    def test_duplicate_daily_summary(self):
        with self.assertRaises(ValueError):
            micro([dict(seed=42, date="2030-01-02", code="600101")] * 375)
