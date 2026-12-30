"""基准重放与逐笔交易不能因为新增诊断而改变。"""

import unittest
from replay import verify, verify_counts


class Replay(unittest.TestCase):
    def test_extra_shadow_and_concurrent_trace(self):
        old = ["O,first", "X,A,foo", "X,W,bar", "O,second"]
        verify(old, ["X,W,bar", "Z,S,1", "O,first", "X,A,foo", "O,second"])
        for broken in [old[::-1], old + ["O,extra"], old + ["X,A,foo"], old[1:]]:
            with self.assertRaises(ValueError):
                verify(old, broken)

    def test_event_coverage(self):
        summary = [dict(arm="317", code="all", sell_chase_sync="5")]
        verify_counts(summary, {"317": 5})
        for observed in [{"317": 6}, {"17": 5}, {}]:
            with self.assertRaises(ValueError):
                verify_counts(summary, observed)
