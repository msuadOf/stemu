"""诊断补丁不得修改原有逻辑。"""

import unittest
from prepare import merge, once


class TraceTest(unittest.TestCase):
    def test_same_position(self):
        first = "@@ -1,2 +1,3 @@\n a\n+one\n b\n"
        second = "@@ -1,2 +1,3 @@\n a\n+two\n b\n"
        self.assertEqual(merge("a\nb\n", first, second), "a\none\ntwo\nb\n")

    def test_context(self):
        with self.assertRaises(ValueError):
            merge("a\nb\n", "@@ -1,2 +1,3 @@\n x\n+extra\n b\n")
        with self.assertRaises(ValueError):
            merge("a\nb\n", "@@ -1,2 +1,1 @@\n a\n-b\n")

    def test_unique(self):
        with self.assertRaises(ValueError):
            once("xxy", "x", "a")
        with self.assertRaises(ValueError):
            once("xy", "z", "a")
