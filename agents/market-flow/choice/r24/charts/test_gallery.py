"""核实同步杀跌索引、版本、上下界和模板接线。"""

import unittest

from gallery import build_index, render, TEMPLATE


def sample(**changes):
    return dict(
        dict(
            arm="16",
            seed="13",
            code="300260",
            day="9",
            tick="22",
            side="S",
            trend="1",
            chasing="2",
            chasing_ids="501/503",
            chase_qty="350",
            active_qty="400",
            owners="2",
        ),
        **changes,
    )


class Index(unittest.TestCase):
    def test_both_versions_remain_independent_at_same_tick(self):
        rows = [
            sample(),
            sample(arm="17", chase_qty="212"),
            sample(arm="316", tick="142"),
            sample(arm="317", tick="252"),
            sample(side="B"),
            sample(chasing="1", chasing_ids="501"),
        ]
        events = build_index(rows, {16: 1, 17: 1, 316: 1, 317: 1})
        self.assertEqual(events["original"]["13/9/300260"][0][22], [[501, 503], 350])
        self.assertEqual(events["original"]["13/9/300260"][1][22], [[501, 503], 212])
        self.assertEqual(list(events["200"]["13/9/300260"][1]), [252])

    def test_bad_evidence_fails_loudly(self):
        for args in [
            dict(chasing_ids="501/501"),
            dict(chase_qty="401"),
            dict(day="26"),
            dict(seed="99"),
            dict(code="812"),
            dict(tick="141"),
            dict(tick="253"),
            dict(tick="21"),
            dict(trend="0"),
            dict(owners="1"),
        ]:
            with self.subTest(**args), self.assertRaises(ValueError):
                build_index([sample(**args)], {16: 1, 17: 0, 316: 0, 317: 0})

    def test_missing_duplicate_or_mismatched_total_fails(self):
        for rows in [[], [sample(), sample()]]:
            with self.assertRaises(ValueError):
                build_index(rows, {16: 1, 17: 0, 316: 0, 317: 0})

    def test_render_preserves_compressed_payload_and_rejects_missing_hooks(self):
        block = '{"blocks":{"key":"kR22R23R24"}}'
        html = render(TEMPLATE.read_text().replace("<!--DATA-->", block), {})
        self.assertIn(block, html)
        self.assertIn("R24 候选", html)
        self.assertIn("R22 统一", html)
        self.assertIn('id="syncEvent"', html)
        self.assertNotIn("执行记忆相对基线", html)
        self.assertIn("目标拍优先", html)
        self.assertIn("priority(a)-priority(b)", html)
        with self.assertRaises(ValueError):
            render("未知模板", {})
