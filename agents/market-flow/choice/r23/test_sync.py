"""按真实追价户匹配风格，三户同拍只计一次。"""

import unittest
from sync import inspect_events


class Sync(unittest.TestCase):
    def test_three_way_group(self):
        events = [
            dict(
                chasing="3",
                chasing_ids="1/2/3",
                side="S",
                code="000812",
                day="2",
                tick="16",
            )
        ]
        lines = [
            "X,A,271,0,1,9,0,1000,200",
            "X,W,271,0,2,0,0,1001,400",
            "X,A,271,0,3,8,1,999,200",
        ]
        style = {1: "Growth", 2: "Growth", 3: "Balanced"}
        r = inspect_events(events, lines, style)[0]
        self.assertEqual(
            (r["group"], r["paid"], r["wait"]), ("Balanced/Growth/Growth", 1, 1)
        )

    def test_duplicate_or_missing_actor(self):
        for owners in ["1/1", "1/3"]:
            event = dict(
                chasing="2",
                chasing_ids=owners,
                side="B",
                code="300260",
                day="2",
                tick="25",
            )
            with self.assertRaises(ValueError):
                inspect_events([event], [], {1: "Growth"})
