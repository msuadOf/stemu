"""同一退出事件按本局亏损反应与五日偏好拆组。"""

import unittest
from groups import cohort, check_match, classify


def event(**fields):
    return dict(
        dict(
            version="base",
            arm="16",
            seed="2001",
            owner="505",
            style="ActiveTrader",
            code="600101",
            reverse="0",
            exit_tick="255",
            entry_tick="257",
            order_tick="256",
            sent="1",
        ),
        **fields,
    )


class Check(unittest.TestCase):
    def test_labels_and_integrity(self):
        self.assertEqual(classify(event()), ("base", 16, "PauseAndReview", 0))
        self.assertEqual(
            classify(event(owner="510", version="trend", reverse="1")),
            ("trend", 16, "PauseAndReview", 1),
        )
        with self.assertRaises(ValueError):
            classify(event(reverse="1"))
        with self.assertRaises(ValueError):
            classify(event(owner="501"))

    def test_exposure(self):
        rows = [
            event(),
            event(owner="515", entry_tick="0", order_tick="0", sent="0"),
            event(owner="520", order_tick="255"),
        ]
        self.assertEqual(
            cohort(rows),
            dict(
                exits=3, reentered=2, previous=1, sent_after=2, full_day=3, next_day=2
            ),
        )
        with self.assertRaises(ValueError):
            cohort([event(), event()])

    def test_disjoint_sources(self):
        check_match([event()], [event(), event(version="trend")])
        with self.assertRaises(ValueError):
            check_match([event()], [event(order_tick="255")])
        with self.assertRaises(ValueError):
            check_match([event(), event()], [event()])

    def test_still_flat_counts_pairs_not_rounds(self):
        from groups import flat

        cases = [
            event(),
            event(exit_tick="512", entry_tick="0", order_tick="0"),
            event(code="300260", entry_tick="0", order_tick="0"),
        ]
        self.assertEqual(flat(cases), {"600101", "300260"})
        with self.assertRaises(ValueError):
            flat(cases + [event(exit_tick="800", entry_tick="0", order_tick="0")])

    def test_paired_by_owner_even_without_an_exit(self):
        from groups import changes

        test = changes(
            [
                event(
                    seed="503", owner="520", reverse="0", entry_tick="0", order_tick="0"
                )
            ]
        )
        selection = [
            r
            for r in test
            if r["arm"] == 16 and r["before"] == "base" and r["after"] == "permute"
        ]
        self.assertEqual(sum(r["accounts"] for r in selection), 135)
        (row,) = [
            r for r in selection if r["was_reverse"] == 0 and r["now_reverse"] == 1
        ]
        self.assertEqual(
            (
                row["accounts"],
                row["flat_before"],
                row["flat_after"],
                row["left"],
                row["added"],
            ),
            (25, 1, 0, 1, 0),
        )
