"""验证实成交叉核对、15 拍复核、技术分、单笔跌幅和离线体积。"""

import unittest
import random
import base64
import gzip
import json
from gallery import intentions, technical, parse, mark, html, SEEDS, PAIRS


def decision(t, want, sent, reason="PositionRisk"):
    act = "Add" if want > 0 else "Reduce" if want else "Hold"
    return parse(
        f"R31,{t},7,DipBuyer,0,Add,PositionRisk,100,0,{act},{reason},{want},{want},200,201,0,1000,202,0,0,0,{sent},0,202,15,202,202,5,0.75"
    )


class Gallery(unittest.TestCase):
    def test_dip(self):
        active = [(120, 7, 200, 201), (120, 7, 100, 202)]
        actual = {(120, 7): [(300, "B")], (135, 7): [(100, "S")]}
        rows = [decision(120, 300, 1), decision(135, -200, 1), decision(136, -200, 0)]
        self.assertEqual(
            intentions(rows, active, actual, {}),
            [[120, 135, 7, 300, -200, 100, "反手"]],
        )
        self.assertFalse(intentions([rows[0], rows[-1]], active, actual, {}))
        self.assertFalse(intentions(rows, [], actual, {}))
        with self.assertRaises(ValueError):
            intentions(rows, active, {(120, 7): [(300, "B")]}, {})

    def test_hold(self):
        rows = [decision(134, 100, 1), decision(139, 0, 0)]
        active = [(134, 7, 100, 201)]
        actual = {(134, 7): [(100, "B")]}
        held = {(139, 7): (134, 201)}
        self.assertEqual(intentions(rows, active, actual, held)[0][-1], "保留")
        self.assertEqual(intentions(rows, active, actual, {})[0][-1], "其他")
        with self.assertRaises(ValueError):
            intentions(rows, active, actual, {(139, 7): (134, 199)})
        with self.assertRaises(ValueError):
            intentions(rows + [rows[-1]], active, actual, held)
        self.assertEqual(
            intentions(
                [rows[0], decision(140, -100, 0, "TakeProfit")], active, actual, {}
            )[0][-1],
            "其他",
        )

    def test_tech(self):
        raw = ["T37,120,2,0,DipBuyer,10,30,345", "T37,120,1,0,Momentum,75,25,-455"]
        self.assertEqual(
            technical(raw + raw, True)[120],
            [2, 2, [1, "Momentum", 75, 25, -455], [2, "DipBuyer", 10, 30, 345]],
        )
        self.assertEqual(technical(raw[:1], False)[120][2], [2, "DipBuyer", 7, 3, 345])
        for extra in ["T37,120,2,0,DipBuyer,10,30,5", "T37,121,7,0,DipBuyer,0,0,2"]:
            with self.assertRaises(ValueError):
                technical(raw + [extra], True)

    def test_drop(self):
        row = dict(
            prior="3227", price="2867", prior_tick="72", tick="74", drop_bp="-1115.5872"
        )
        self.assertAlmostEqual(mark(row), -3600000 / 3227)
        for field, value in [
            ("prior_tick", "75"),
            ("tick", "136"),
            ("drop_bp", "-19.25"),
            ("price", "0"),
        ]:
            with self.assertRaises(ValueError):
                mark(dict(row, **{field: value}))

    def test_offline(self):
        self.assertEqual(len(SEEDS), 7)
        self.assertFalse(set(SEEDS) & {7, 13, 89, 503, 2001, 2004, 2018})
        self.assertEqual(PAIRS["intent_hold"][0], "wait_budget")
        self.assertEqual(PAIRS["tech_div"][0], "wait_budget")
        self.assertEqual(PAIRS["budget"][0:2], ("wait_adapt", "wait_budget"))
        data = [["实际", "</script>"]]
        content = html(data)
        self.assertNotIn("__DATA__", content)
        encoded = content.split('atob("')[1].split('"')[0]
        self.assertEqual(json.loads(gzip.decompress(base64.b64decode(encoded))), data)
        with self.assertRaises(ValueError):
            html([base64.b64encode(random.Random(37).randbytes(800000)).decode()])

    def test_identify_move(self):
        from gallery import confirm_move

        r = dict(
            prior="3227", price="2867", prior_tick="72", tick="74", drop_bp="-1115.5872"
        )
        trades = [[] for _ in range(239)]
        trades[72 - 15] = [["S", 42, "R", 235, "R", 100, 3227]]
        trades[74 - 15] = [["S", 267, "R", 230, "R", 600, 2867]]
        confirm_move(trades, r)
        trades[73 - 15] = [["B", 2, "R", 15, "R", 400, 2915]]
        with self.assertRaises(ValueError):
            confirm_move(trades, r)

    def test_cases(self):
        from gallery import select, VERSIONS

        rows = {
            (a, v): dict(seed=str(SEEDS[0]), day="2", code="300260", tick="74")
            for a in (16, 316)
            for v in VERSIONS
        }
        cases = select(rows)
        self.assertEqual(
            {(a, s) for a, s, *_ in cases}, {(a, s) for a in (16, 316) for s in SEEDS}
        )
        self.assertEqual(len({tuple(c[:4]) for c in cases}), len(cases))
        rows[16, "base"]["seed"] = "7"
        with self.assertRaises(ValueError):
            select(rows)

    def test_arrival(self):
        from gallery import arrivals

        trade = [
            "O,1,72,0,B,R,T,100,2,504,72,66,3227,15,23",
            "O,1,74,0,S,R,R,600,267,230,34,74,2867,26,71",
        ]

        def fill(t, side, q, p, b, s):
            return f"F31,1,{t}," + json.dumps(
                {
                    "Execution": dict(
                        code=0,
                        maker=s,
                        taker=b,
                        side=side,
                        qty=q,
                        price_cents=p,
                        before=dict(bid_cents="2867", ask_cents="3227"),
                    )
                }
            )

        data = [
            fill(72, "Buy", 100, 3227, 15, 23),
            fill(74, "Sell", 600, 2867, 26, 71),
            *trade,
        ]
        self.assertEqual(arrivals(data, 0), {74: [[3227, 2867, 2867, 3227, False]]})
        with self.assertRaises(ValueError):
            arrivals(data[1:], 0)
        with self.assertRaises(ValueError):
            arrivals([data[0], data[1].replace("2867", "2868"), *trade], 0)

    def test_later_fill(self):
        from gallery import sold

        rows = [
            "O,1,33,0,S,R,R,100,12,7,18,33,3020,5,6",
            "O,1,57,0,B,R,R,200,23,7,57,32,2980,13,2",
            "O,1,255,0,A,T,R,100,501,7,251,32,2978,16,2",
        ]
        self.assertEqual(sold(rows, 0)[32, 7], 300)
        self.assertEqual(sold(rows, 0)[33, 7], 100)
        self.assertFalse(sold(rows, 1))

    def test_seed_panel(self):
        from gallery import dots

        a = {
            (16, "base", s): dict(
                zero="11850", two="1200", minutes="29625", missing_bid="1", jump100="3"
            )
            for s in SEEDS
        }
        b = {k: dict(retail_filled="100", retail_orders="250") for k in a}
        c = {k: dict(reviewed="12", reversed="3") for k in a}
        self.assertEqual(
            dots((16, "base"), a, b, c)[0], [SEEDS[0], 40, 1200, 40, 25, 1, 3]
        )
        c[16, "base", SEEDS[1]]["reviewed"] = "0"
        with self.assertRaises(ValueError):
            dots((16, "base"), a, b, c)

    def test_unsupported_style(self):
        with self.assertRaises(ValueError):
            technical(["T37,120,2,0,Unknown,10,30,345"], True)
        self.assertEqual(
            technical(["T37,120,2,0,Dormant,10,30,345"], True)[120][2][1], "Dormant"
        )
