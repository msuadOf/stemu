"""检验两版代码共用的分支插桩。"""

import unittest
from instrument import replace, trace


class TraceTest(unittest.TestCase):
    def test_missing(self):
        with self.assertRaises(ValueError):
            replace("xxx", "a", "b")

    def test_multiple(self):
        with self.assertRaises(ValueError):
            replace("aa", "a", "b")

    def test_scope(self):
        with self.assertRaises(ValueError):
            trace("旧代码")
