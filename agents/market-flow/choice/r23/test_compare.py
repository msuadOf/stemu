"""同种子比较和图廊标签不能混用旧版口径。"""

import unittest

from compare import join, header, paired


class Evidence(unittest.TestCase):
    def test_intersection_must_match(self):
        m = dict(arm="17", code="all", seed="7", two="5", cv="0.4")
        r = dict(m, sell_chase_sync="3")
        self.assertEqual(join([m], [r])[17, "7", "all"]["sell_chase_sync"], "3")
        for invalid in ([], [dict(r, two="6")], [r, r], [dict(r, seed="8")]):
            with self.assertRaises(ValueError):
                join([m], invalid)

    def test_paired_direction_does_not_compare_across_seeds(self):
        a = {"7": {"cv": "1"}, "13": {"cv": "2"}}
        b = {"13": {"cv": "1.5"}, "7": {"cv": "1.1"}}
        self.assertEqual(paired(a, b, "cv"), (1, 0, 1, 0))
        with self.assertRaises(ValueError):
            paired(a, {"7": b["7"]}, "cv")
        self.assertEqual(paired(a, {**b, "7": {"cv": ""}}, "cv"), (1, 0, 0, 1))

    def test_labels_preserve_packed_data(self):
        blob = "R22q2R22"
        template = (
            "<title>R22 · 机构委托与执行记忆</title><b>R22</b>基线与执行记忆" + blob
        )
        text = header(template)
        self.assertIn("R22 统一", text)
        self.assertIn("R23 异质", text)
        self.assertTrue(text.endswith(blob))
        with self.assertRaises(ValueError):
            header("不认识的图廊")
