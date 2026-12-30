import unittest
from history_check import jobs, path_record


class TestValidation(unittest.TestCase):
    def test_jobs(self):
        items = jobs("x")
        self.assertEqual(len(items), 62)
        self.assertEqual(len(set(items)), 62)
        self.assertEqual(sum(v.startswith("retry/") for root, v, *_ in items), 42)

    def test_paths(self):
        days = [dict(prev=str(100 - i), close=str(99 - i)) for i in range(25)]
        self.assertEqual(path_record(days), (25, 25, 2500))
        days[10]["prev"] = "91"
        with self.assertRaises(ValueError):
            path_record(days)
