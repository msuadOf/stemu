"""覆盖同撤、撤尽、拍末缺档和重复互认的不同口径。"""

from unittest import TestCase

from support import groups, mark_recurrence


def row(owner, qty, depth=3000):
    return dict(
        review=dict(support=6, required=4, offered=300, executed=200, ready=True),
        owner=owner,
        qty=qty,
        price=115,
        bid=115,
        depth=depth,
        reason="stay",
        code="300260",
        time=66,
    )


class Support(TestCase):
    def test_whole_level_refilled(self):
        rows = [row(526, 1300), row(528, 1700)]
        (hit,) = groups(rows, {(66, "300260"): 115})
        self.assertEqual((hit["whole"], hit["blank"], hit["mutual"]), (1, 0, 1))
        self.assertEqual((hit["support"], hit["required"]), ("6|6", "4|4"))
        self.assertEqual((hit["offered"], hit["executed"]), (600, 400))

    def test_other_trader(self):
        rows = [row(526, 1300), row(528, 1600)]
        (hit,) = groups(rows, {(66, "300260"): 0})
        self.assertEqual((hit["whole"], hit["blank"], hit["mutual"]), (0, 0, 0))

    def test_three_owners_cost(self):
        rows = [row(526, 1200), row(528, 1500), dict(row(530, 300), reason="cost")]
        (hit,) = groups(rows, {(66, "300260"): 0})
        self.assertEqual((hit["whole"], hit["blank"], hit["mutual"]), (1, 1, 0))
        rows[2]["reason"] = "stay"
        (hit,) = groups(rows, {(66, "300260"): 0})
        self.assertEqual(hit["mutual"], 1)

    def test_distinct(self):
        rows = [
            row(526, 1200),
            dict(row(528, 1800), time=67),
            dict(row(530, 900), price=114),
        ]
        self.assertEqual(groups(rows, {}), [])
        with self.assertRaises(ValueError):
            groups([row(526, 1300), row(528, 1700, 3500)], {(66, "300260"): 0})

    def test_spacing(self):
        rows = [
            dict(code="300260", day=4, tick=t, owners="526|528", mutual=1)
            for t in (17, 21, 25, 32)
        ]
        rows.extend(
            [dict(rows[0], tick=36, day=5), dict(rows[0], tick=40, owners="528|530")]
        )
        mark_recurrence(rows)
        self.assertEqual([r["gap"] for r in rows], [0, 4, 4, 7, 0, 0])
        self.assertEqual([r["periodic"] for r in rows], [0, 0, 1, 0, 0, 0])

    def test_no_sale_at_lower_price(self):
        # 更高档另有买家，原价自救单被更高报价接替后同撤，不得算互认或撤尽买一。
        rows = [
            dict(row(o, 300), bid=116, depth=100, reason="outbid", review=None)
            for o in (526, 528)
        ]
        (hit,) = groups(rows, {(66, "300260"): 116})
        self.assertEqual(
            (hit["whole"], hit["mutual"], hit["support"], hit["executed"]),
            (0, 0, "-|-", 0),
        )

    def test_ambiguous_review(self):
        # 对于同一组决策，申报量不得低于实成量。
        rows = [row(526, 1300), row(528, 1700)]
        rows[0]["review"]["executed"] = 400
        with self.assertRaises(ValueError):
            groups(rows, {(66, "300260"): 115})
