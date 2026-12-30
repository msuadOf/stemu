"""分开验证新报、实成、首选复核和跨版本关联。"""

from pathlib import Path
import base64
import gzip
import json
import random
import unittest
import tempfile

from gallery import (
    observed,
    review,
    verify_case,
    encode,
    html,
    read_summary,
    require_cases,
)


def order(oid, tick, owner, qty, side, plan=None):
    row = dict(
        order=oid, account=str(owner), code=0, plan=plan, side=side, qty=str(qty)
    )
    return f"F31,1,{tick}," + json.dumps({"Submitted": row})


def sample():
    return [
        order(1, 16, 17, 200, "Buy"),
        order(2, 17, 512, 100, "Sell"),
        order(3, 18, 77, 400, "Sell"),
        order(4, 254, 520, 100, "Buy", {"owner": 520}),
        order(5, 16, 504, 300, "Buy"),
        order(6, 19, 81, 300, "Buy"),
        "O,1,16,0,N,R,B,200,17",
        "O,1,16,0,N,T,B,300,504",
        "O,1,17,0,N,T,S,100,512",
        "O,1,18,0,N,R,S,400,77",
        "O,1,19,0,N,R,B,300,81",
        "O,1,254,0,N,P,B,100,520",
        "O,1,17,0,S,R,T,100,17,512,16,17,30512,1,2",
        "O,1,255,0,A,P,R,100,520,77,254,18,30511,4,3",
    ]


FIRST = "R31,3334,209,Momentum,3,Add,InsufficientHistory,33500,3,Reduce,PersonalAnalysis,-800,-800,30712,30804,0,1500,30595,0,0,0,1,0,30822,13,33203,33203,-2182,0.85"
PENDING = "R31,3335,431,Momentum,3,Add,InsufficientHistory,26600,3,Reduce,PersonalAnalysis,-500,-500,30712,30804,0,900,30860,1,1,0,0,0,30813,13,30988,30988,-1985,0.85"


class Gallery(unittest.TestCase):
    def test_first_partial_and_close(self):
        output, _ = observed(sample(), 1, 0)
        self.assertEqual(output["sides"], [3, 2, 1])
        self.assertEqual(output["retail"], [3, 2, 0])
        self.assertEqual(output["retail_buys"], 2)
        self.assertEqual(output["new"][1], [2, 0, 1, 0])
        self.assertEqual(output["new"][2], [0, 1, 0, 0])
        self.assertEqual(output["new"][-1], [0] * 4)

    def test_same_minute(self):
        events = sample() + [
            order(7, 19, 521, 100, "Sell"),
            "O,1,19,0,N,T,S,100,521",
            "O,1,19,0,B,R,T,100,81,521,19,19,30509,6,7",
        ]
        out, _ = observed(events, 1, 0)
        self.assertEqual(out["retail"], [3, 3, 1])
        self.assertEqual(out["new"][4], [1, 1, 1, 1])

    def test_orders_must_reconcile(self):
        for i, repl in [
            (6, "O,1,16,0,N,T,B,200,17"),
            (8, "O,1,17,0,N,T,S,200,512"),
            (12, "O,1,17,0,S,R,T,200,17,512,16,17,30512,1,2"),
            (13, "O,1,255,0,A,P,R,100,521,77,254,18,30511,4,3"),
        ]:
            rows = sample()
            rows[i] = repl
            with self.assertRaises(ValueError):
                observed(rows, 1, 0)
        with self.assertRaises(ValueError):
            observed(sample() + [sample()[0]], 1, 0)

    def test_review_repeated(self):
        output = review([PENDING, FIRST], 14, 3, {(19, 209): [(300, "S")]})
        self.assertEqual([x[:2] for x in output], [[19, 209], [20, 431]])
        self.assertEqual(
            output[0][2:7], ["InsufficientHistory", 33500, -2182, -800, 300]
        )
        self.assertEqual(output[1][6:8], [0, "保留旧单"])
        self.assertEqual(review([PENDING], 14, 4, {}), [])
        self.assertEqual(review([PENDING], 15, 3, {}), [])
        self.assertEqual(review([PENDING.replace("26600,3", "26600,2")], 14, 3, {}), [])
        with self.assertRaises(ValueError):
            review([FIRST], 14, 3, {})
        with self.assertRaises(ValueError):
            review([FIRST], 14, 3, {(19, 209): [(300, "B")]})

    def test_case_cross_check(self):
        rows = review([PENDING], 14, 3, {})
        ref = [
            dict(
                tick="20",
                owner="431",
                score="-1985",
                driver="Trend",
                held=900,
                initial="InsufficientHistory",
                add=26600,
                reduce=500,
                without_driver="78",
                supported="0",
            )
        ]
        result = verify_case(rows, ref)
        self.assertEqual(result[0][-1], "Trend")
        self.assertEqual(result[0][-2], 78)
        for wrong in [
            [],
            ref + ref,
            [dict(ref[0], score="0")],
            [dict(ref[0], owner="219")],
            [dict(ref[0], held=100)],
            [dict(ref[0], without_driver="-1")],
            [dict(ref[0], reduce=200)],
            [dict(ref[0], add=400)],
            [dict(ref[0], initial="PositionRisk")],
        ]:
            with self.assertRaises(ValueError):
                verify_case(rows, wrong)

    def test_market(self):
        with tempfile.TemporaryDirectory() as folder:
            p = Path(folder)
            (p / "fill").mkdir()
            (p / "final").mkdir()
            (p / "final/market.csv").write_text(
                "version,arm,days,minutes,zero_pct,two,missing_bid,frozen60,no_trade,day_all_p50,minute_p90,spread_p50,jump100\n"
                + "".join(
                    f"base,{a},875,207375,66.27,7420,1416,4,5,2.2754,0,0.39,87\n"
                    for a in (16, 316)
                )
            )
            h = "version,arm,retail_orders,retail_filled,retail_pct,retail_zero_orders,retail_zero_filled,retail_zero_pct\n"
            rows = [f"base,{a},100,37,37.0,25,3,12.0\n" for a in (16, 316)]
            f = p / "fill/market.csv"
            f.write_text(h + "".join(rows))
            self.assertEqual(
                read_summary(p, ["base"])[1],
                [316, "base", 66.27, 7420, 37, 12, 1416, 4, 5, 2.2754, 0, 0.39, 87],
            )
            for bad in [
                rows[:1],
                rows + rows,
                [line.replace("100,37", "50,37") for line in rows],
            ]:
                f.write_text(h + "".join(bad))
                with self.assertRaises(ValueError):
                    read_summary(p, ["base"])

    def test_size_boundary(self):
        text = base64.b64encode(random.Random(36).randbytes(800000)).decode()
        with self.assertRaisesRegex(ValueError, "超过体积限制"):
            html([text])

    def test_offline(self):
        data = [["甲", "</script>"], ",,,"]
        self.assertEqual(
            json.loads(gzip.decompress(base64.b64decode(encode(data)))), data
        )
        self.assertEqual(encode(data), encode(data))
        self.assertNotIn("__DATA__", html(data))
        self.assertNotIn("甲</script>", html(data))
        with self.assertRaises(ValueError):
            encode([float("nan")])

    def test_feedback(self):
        from gallery import feedback

        w = [
            "W36,3340,282,3,drop,0,0,0,-1,0,1,0",
            "W36,3355,209,3,review,38,178,32,261,0.785372198386115,0,0",
            "W36,3356,424,3,recall,0,0,0,-1,0.20693845664187957,0,1",
        ]
        t = "T36,23,3,513,Sell,22,3600,29857,29836,29761,29768,29768,310,0"
        actual = {(41, 424): [(300, "B")]}
        out = feedback([*w, t], 14, 3, actual)
        self.assertEqual(out[25], [["drop", 282]])
        self.assertEqual(out[40], [["review", 209, 38, 178, 32, 261, 0]])
        self.assertEqual(out[41], [["recall", 424, 1]])
        self.assertEqual(feedback([t], 1, 3, {})[23], [["Sell", 513, 1, 29857, 29836]])
        self.assertEqual(feedback([*w, t], 14, 2, {}), {})
        with self.assertRaises(ValueError):
            feedback(w, 14, 3, {})
        with self.assertRaises(ValueError):
            feedback([t.replace("29836", "29999")], 1, 3, {})
        with self.assertRaises(ValueError):
            feedback([w[0].replace("drop", "new")], 14, 3, {})

    def test_wait_budget(self):
        from gallery import PAIRS

        self.assertEqual(PAIRS["wait_budget"][0], "cage_wide10")
        self.assertEqual(len(PAIRS), 10)

    def test_selection(self):
        cases = [
            [316, s, 14, "600101", "样本", 19, "flip_open"]
            for s in (2004, 7, 13, 89, 503, 2001, 2018)
        ]
        cases.append([16, 7, 1, "600610", "样本", 31, "combined"])
        require_cases(cases)
        for bad in (cases[:-1], cases + cases[:1], cases[1:], cases[:2] + cases[3:]):
            with self.assertRaises(ValueError):
                require_cases(bad)
