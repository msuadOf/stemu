"""锁定散户与做 T 的新单分母、首笔归因、跨午休和收盘实成。"""

import json
import unittest

from flows import scan, summarize, group


def fact(t, name, **x):
    return f"F31,1,{t}," + json.dumps({name: dict(code=0, **x)})


def submit(t, oid, who, side, qty=200):
    phase = "Continuous" if 16 <= t <= 252 else "Auction"
    return [
        f"N31,{t},{oid},{phase},Fixed(1001),{side},{qty},1000,1002",
        fact(
            t,
            "Submitted",
            order=oid,
            account=str(who),
            motive={"Retail": {}} if who <= 500 else "InstitutionIntraday",
            side=side,
            qty=str(qty),
            plan=None,
        ),
    ]


def trade(t, sell, buy, side, qty=100):
    return fact(t, "Execution", maker=sell, taker=buy, side=side, qty=str(qty))


def end(t, oid, who, reason="DayEnd", qty=100):
    return fact(
        t, "Terminated", account=str(who), order=oid, reason=reason, qty=str(qty)
    )


def sample():
    return [
        *submit(8, 1, 501, "Buy", 100),
        *submit(16, 2, 12, "Sell"),
        trade(16, 2, 1, "Sell"),
        *submit(16, 3, 505, "Buy", 100),
        trade(16, 2, 3, "Buy"),
        *submit(135, 4, 5, "Buy"),
        *submit(136, 5, 501, "Sell", 100),
        trade(136, 5, 4, "Sell"),
        *submit(140, 6, 6, "Sell", 100),
        *submit(140, 7, 7, "Buy", 100),
        "J31,7,PriceCageExceeded",
        end(140, 7, 7, "Aborted"),
        *submit(141, 8, 503, "Buy", 100),
        end(156, 8, 503, "Voluntary"),
        *submit(254, 9, 511, "Buy", 100),
        trade(255, 6, 9, None),
        end(255, 4, 5),
    ]


def counts(lines=None, amounts=None):
    if amounts is None:
        amounts = {
            (16, 0): 200,
            (135, 0): 0,
            (136, 0): 100,
            (140, 0): 0,
            (141, 0): 0,
            (255, 0): 100,
        }
    return summarize(group(scan(sample() if lines is None else lines, amounts)))


class Flows(unittest.TestCase):
    def test_denom(self):
        r = counts()
        self.assertEqual(
            (r["retail_orders"], r["retail_filled"], r["retail_pct"]), (4, 3, 75)
        )
        self.assertEqual((r["retail_rejected"], r["retail_accepted_pct"]), (1, 100))
        self.assertEqual(
            (r["retail_zero_orders"], r["retail_zero_filled"], r["retail_zero_pct"]),
            (3, 2, 66.6667),
        )
        self.assertEqual(
            (r["t_orders"], r["t_filled"], r["t_zero_orders"], r["t_zero_filled"]),
            (3, 2, 1, 0),
        )

    def test_first_execution(self):
        r = counts()
        self.assertEqual(
            [
                r["retail_" + k]
                for k in ("active", "same_passive", "later", "close", "full")
            ],
            [1, 0, 1, 1, 2],
        )
        self.assertEqual(r["retail_wait_p50"], 58)
        self.assertEqual((r["retail_queued15"], r["retail_filled15"]), (1, 1))
        self.assertEqual((r["t_queued15"], r["t_filled15"]), (1, 0))
        self.assertEqual(r["t_cancelled"], 1)
        self.assertIsNone(r["t_wait_p50"])

    def test_same_tick_passive(self):
        events = (
            submit(16, 1, 1, "Sell", 100)
            + submit(16, 2, 501, "Buy", 100)
            + [trade(16, 1, 2, "Buy")]
        )
        self.assertEqual(counts(events, {(16, 0): 100})["retail_same_passive"], 1)

    def test_missing_terminal(self):
        with self.assertRaises(ValueError):
            counts(sample()[:-1])

    def test_bad_cage(self):
        rows = [r for r in sample() if not r.startswith("J31")]
        with self.assertRaises(ValueError):
            counts(rows)
        with self.assertRaises(ValueError):
            counts([r.replace("PriceCageExceeded", "Unknown") for r in sample()])

    def test_quantity(self):
        with self.assertRaises(ValueError):
            counts(sample()[:-1] + [end(255, 4, 5, qty=200)])
        with self.assertRaises(ValueError):
            counts(
                amounts={
                    (16, 0): 0,
                    (135, 0): 0,
                    (136, 0): 100,
                    (140, 0): 0,
                    (141, 0): 0,
                    (255, 0): 100,
                }
            )

    def test_direction(self):
        for bad in [
            trade(136, 4, 5, "Sell"),
            trade(136, 5, 4, "Buy"),
            trade(136, 5, 4, None),
        ]:
            rows = sample()
            rows[rows.index(trade(136, 5, 4, "Sell"))] = bad
            with self.assertRaises(ValueError):
                counts(rows)

    def test_duplicate(self):
        with self.assertRaises(ValueError):
            counts([*sample(), *submit(200, 6, 1, "Sell")])

    def test_no_denom(self):
        row = counts(submit(16, 1, 1, "Buy", 100) + [end(255, 1, 1)], {(16, 0): 0})
        self.assertIsNone(row["t_pct"])
        self.assertEqual(row["retail_pct"], 0)
        self.assertEqual(row["retail_expired"], 1)

    def test_bad_termination(self):
        for bad in ["unknown", "Expired", "DayEnd"]:
            rows = sample()
            rows[rows.index(end(156, 8, 503, "Voluntary"))] = end(156, 8, 503, bad)
            with self.assertRaises(ValueError):
                counts(rows)

    def test_sides(self):
        from flows import by_side

        sides = by_side(
            scan(
                sample(),
                {
                    (16, 0): 200,
                    (135, 0): 0,
                    (136, 0): 100,
                    (140, 0): 0,
                    (141, 0): 0,
                    (255, 0): 100,
                },
            )
        )
        buy = summarize(sides["Buy"])
        sell = summarize(sides["Sell"])
        self.assertEqual((buy["retail_orders"], buy["retail_pct"]), (2, 50))
        self.assertEqual((sell["retail_orders"], sell["retail_pct"]), (2, 100))
        self.assertEqual((buy["t_later"], sell["t_active"]), (0, 1))
        self.assertEqual(summarize(sides["Buy"] + sides["Sell"]), counts())

    def test_baseline(self):
        from flows import verify_reference

        row = {
            "retail_orders": 11,
            "retail_zero_orders": 8,
            "retail_zero_filled": 1,
            "t_zero_orders": 20,
        }
        ref = {
            "retail_sent": "11",
            "retail_orders": "8",
            "later_filled": "1",
            "TB": "13",
            "TS": "7",
        }
        verify_reference(row, ref)
        for k in ref:
            with self.assertRaises(ValueError):
                verify_reference(row, {**ref, k: "99"})
