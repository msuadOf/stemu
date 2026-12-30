"""对比页必须保留零成交、拍末盘口和申报三个独立事实。"""

import base64
import gzip
import json
import unittest

from compare import orders, packet, groups, decode_label, relabel, row


class Checks(unittest.TestCase):
    def test_controls(self):
        record = {"title": "测试方向", "note": "独立判断"}
        self.assertEqual(decode_label("trend:测试方向:独立判断"), ("trend", record))
        with self.assertRaises(ValueError):
            decode_label("../x:轨道:说明")
        with self.assertRaises(ValueError):
            decode_label("trend:实验:</script>")

    def test_no_duplicate_variants(self):
        with self.assertRaises(ValueError):
            groups(["trend:不同偏好:说明", "trend:不同偏好:说明"])

    def test_submission(self):
        data = orders(
            [
                "O,1,16,3,N,T,B,100,501",
                "O,1,16,3,N,T,S,200,503",
                "O,1,16,3,N,P,S,300,504",
                "O,1,16,3,N,R,B,100,1",
                "O,1,255,3,N,T,B,100,501",
                "O,1,16,3,B,T,P,100,501,504,16,16,30000,11,10",
            ]
        )
        self.assertEqual(data, {(1, "600101", 16): [2, 2, 200, 500, 1, 1]})

    def test_unknown_source(self):
        for bad in [
            "O,1,16,3,N,T,A,100,501",
            "O,1,16,3,N,X,B,100,501",
            "O,1,16,3,N,R,S,0,1",
            "O,1,16,5,N,T,B,100,501",
        ]:
            with self.assertRaises(ValueError):
                orders([bad])

    def test_no_fill_without_observation(self):
        self.assertEqual(
            row(["", "0", "0", "30214", "30215", "0", "0", "0"]),
            [30214, 30215, 0, None, 0, 0],
        )
        self.assertEqual(
            row(["30214", "500", "15107000", "", "30215", "100", "300", "100"]),
            [None, 30215, 500, 30214, 300, 100],
        )
        for bad in [
            ["30214", "0", "0", "", "30215", "0", "0", "0"],
            ["", "0", "0", "30215", "30215", "0", "0", "0"],
            ["30214", "500", "15107000", "", "30215", "0", "300", "100"],
        ]:
            with self.assertRaises(ValueError):
                row(bad)

    def test_one_cent(self):
        tick = [30214, 30215, 0, None, 0, 0, 1, 2, 100, 300, 1, 2]
        facts, block = packet([tick] * 237)
        self.assertEqual(facts, dict(both=237, one=237, b=237, s=474, tb=237, ts=474))
        self.assertEqual(
            json.loads(gzip.decompress(base64.b64decode(block))), [tick] * 237
        )
        with self.assertRaises(ValueError):
            packet([tick] * 236)

    def test_empty_levels(self):
        empty = [None, None, 0, None, 0, 0, 0, 0, 0, 0, 0, 0]
        facts, _ = packet([empty] * 237)
        self.assertEqual(facts, dict(both=0, one=0, b=0, s=0, tb=0, ts=0))

    def test_translation_keeps_data(self):
        text = "R25 · 等待与重评组合 ← R25 总览 计划受理 R22 统一 R25wDzR22"
        self.assertEqual(
            relabel(text, "趋势偏好"),
            "R30 · 趋势偏好 ← R30 总览 计划申报 main R25wDzR22",
        )

    def test_export_labels(self):
        from compare import daily_versions

        rows = ["code,version,accepted", "600101,base,1", "600101,memory,0"]
        self.assertEqual(
            daily_versions(rows, "cross"),
            "code,version,submitted\n600101,main,1\n600101,cross,0\n",
        )
        with self.assertRaises(ValueError):
            daily_versions(rows + ["600101,other,1"], "cross")
