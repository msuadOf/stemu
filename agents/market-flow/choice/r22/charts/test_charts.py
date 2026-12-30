"""机构计划的分时归因、缺失与抽样边界。"""

import base64
import gzip
import json
import unittest

from charts import parse, enrich, choose, encode


class GalleryTests(unittest.TestCase):
    def test_partial_fill_and_cross_noon_are_matched_to_original_ticket(self):
        rows = [
            "O,1,135,2,N,P,B,900,511",
            "O,1,135,2,B,P,R,400,511,289,135,125,1234,17,25",
            "O,1,136,2,N,P,S,500,515",
            "O,1,136,2,S,P,P,200,511,515,135,136,1233,17,28",
            "O,1,138,2,S,P,H,100,511,529,135,138,1233,17,30",
        ]
        data = parse(rows, 1)
        chart = dict(
            pts=[
                [135, 1234, 1234, 400, 1233, 1235, 400, 0],
                [136, 1233, 1233, 200, 1233, 1234, 0, 200],
                [138, 1233, 1233, 100, 1233, 1234, 0, 100],
            ]
        )
        enrich(chart, data[1, "300260"])
        self.assertEqual(
            chart["orders"][0],
            [
                135,
                511,
                "B",
                900,
                [[135, 400, 1234, "A"], [136, 200, 1233, "P"], [138, 100, 1233, "P"]],
            ],
        )
        self.assertEqual(chart["active"], 600)
        self.assertEqual(chart["passive"], 300)
        self.assertEqual(chart["delayed"], 300)
        self.assertEqual(chart["max_delay"], 3)
        self.assertEqual(chart["accepted"], 1400)
        self.assertEqual(chart["orders"][1][4], [[136, 200, 1233, "A"]])
        self.assertEqual(
            chart["market"], {"135": [400, 0], "136": [0, 200], "138": [0, 100]}
        )

    def test_same_tick_passive_no_fill_self_and_auction_are_separate(self):
        rows = [
            "O,1,1,0,N,P,B,100,509",
            "O,1,10,0,A,P,H,100,509,528,1,1,287,1,2",
            "O,1,17,0,N,P,B,300,509",
            "O,1,17,0,N,P,S,100,511",
            "O,1,17,0,S,P,H,100,509,528,17,17,288,4,9",
            "O,1,18,0,S,P,T,100,509,509,17,18,288,4,11",
            "O,1,255,0,A,P,H,100,509,528,17,254,288,4,12",
        ]
        chart = dict(
            pts=[
                [17, 288, 288, 100, 287, 289, 0, 100],
                [18, 288, 288, 100, 287, 289, 0, 0],
            ]
        )
        enrich(chart, parse(rows, 1)[1, "000812"])
        self.assertEqual(chart["accepted"], 400)
        self.assertEqual(chart["active"], 0)
        self.assertEqual(chart["passive"], 100)
        self.assertEqual(chart["delayed"], 0)
        self.assertEqual(chart["max_delay"], 0)
        self.assertEqual(len(chart["orders"][1][4]), 0)
        self.assertEqual(chart["orders"][0][4], [[17, 100, 288, "P"]])

    def test_no_silent_order_mismatch_or_cross_day(self):
        order = "O,1,25,2,N,P,B,300,511"
        fill = "O,1,25,2,B,P,R,200,511,289,25,15,1234,17,25"
        for rows in (
            [order, order],
            [fill],
            [order, fill, fill],
            [order, fill, fill.replace("200", "100").replace(",17,", ",18,")],
            [order, fill.replace(",1,25,", ",2,25,")],
            [order, fill.replace(",1,25,", ",1,26,")],
            [order.replace(",300,", ",0,")],
        ):
            with self.assertRaises(ValueError):
                parse(rows, 2)
        with self.assertRaises(ValueError):
            enrich(
                dict(pts=[[25, 1234, 1234, 200, 1233, 1234, 0, 200]]),
                parse([order, fill], 1)[1, "300260"],
            )

    def test_offline_payload_uses_individual_lossless_blocks(self):
        original = [dict(pts=[[10, None, None, 0, None, None, 0, 0]], orders=[])]
        self.assertEqual(
            json.loads(gzip.decompress(base64.b64decode(encode(original)))), original
        )
        self.assertEqual(encode(original), encode(original))

    def test_extreme_is_paired_and_median_per_stock(self):
        from charts import g

        data = {}
        for i, code in enumerate(g.CODES):
            for seed in [7, 13, 2004]:
                base = dict(
                    zero={7: 50, 13: 60, 2004: 70}[seed],
                    two=25,
                    prev=100,
                    close=99,
                    active=50,
                    delayed=0,
                    max_delay=0,
                )
                data[seed, 1, code] = (
                    base,
                    dict(base, two=30 if i == 2 and seed == 7 else 25),
                )
        chosen = choose(data)
        self.assertTrue(all((13, 1, code) in chosen for code in g.CODES))
        self.assertIn(g.FIXED, chosen)
        self.assertIn("双向分钟增幅最大", chosen[7, 1, g.CODES[2]])
        self.assertFalse(any("双向分钟减幅最大" in names for names in chosen.values()))
