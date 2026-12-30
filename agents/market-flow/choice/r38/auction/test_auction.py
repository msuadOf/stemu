"""开盘归因的成交、拒单与边界检查。"""

import unittest

from auction import scan, band, gap_bp

SAMPLE = """N31,256,1,CallAuction,Fixed(980),Buy,200,0,0
N31,265,2,CallAuction,Fixed(910),Sell,300,980,0
F31,2,1,{"Submitted":{"order":1,"account":"501","code":0,"motive":{"InstitutionPlan":{"opinion":{}}},"side":"Buy","qty":"200"}}
F31,2,10,{"Submitted":{"order":2,"account":"111","code":0,"motive":{"Retail":{"style":"Panic","action":"Exit","reason":"PositionRisk"}},"side":"Sell","qty":"300"}}
F31,2,10,{"Execution":{"code":0,"maker":2,"taker":1,"side":null,"qty":"200","price_cents":"910"}}
F31,2,11,{"Terminated":{"order":2,"account":"111","code":0,"qty":"100","reason":"Voluntary"}}
"""
KEY = (2, "000812")
DAYS = {
    KEY: dict(prev=1000, lower=900, upper=1100, opening=910, qty=200, amount=182000)
}


class TestOpen(unittest.TestCase):
    def test_last_tick_and_no_active_leg(self):
        buy, sell = scan(SAMPLE.splitlines(), DAYS)
        self.assertEqual(
            (buy["role"], sell["role"], sell["reason"]),
            ("InstitutionPlan", "Retail", "PositionRisk"),
        )
        self.assertEqual(
            (buy["filled"], sell["filled"], sell["qty"], sell["state"]),
            (200, 200, 300, "accepted"),
        )

    def test_breaks_ledger(self):
        for bad in [
            SAMPLE.replace("Fixed(910)", "Fixed(911)"),
            SAMPLE.replace("null", '"Sell"'),
            SAMPLE.replace('"maker":2', '"maker":1'),
            SAMPLE.replace('"qty":"200","price', '"qty":"199","price'),
        ]:
            with self.assertRaises(ValueError):
                scan(bad.splitlines(), DAYS)

    def test_market_reject_and_cancel(self):
        lines = """N31,256,1,CallAuction,Market,Buy,200,0,0
J31,1,PhaseRejected
F31,2,1,{"Submitted":{"order":1,"account":"527","code":0,"motive":{"Hot":{"style":"Relay"}},"side":"Buy","qty":"200"}}
F31,2,1,{"Terminated":{"order":1,"account":"527","code":0,"qty":"200","reason":"Aborted"}}
N31,256,2,CallAuction,Lowest,Sell,200,0,0
F31,2,1,{"Submitted":{"order":2,"account":"515","code":0,"motive":"InstitutionIntraday","side":"Sell","qty":"200"}}
F31,2,2,{"Terminated":{"order":2,"account":"515","code":0,"qty":"200","reason":"Voluntary"}}
"""
        a, b = scan(
            lines.splitlines(), {KEY: dict(DAYS[KEY], opening=None, qty=0, amount=0)}
        )
        self.assertEqual(
            (a["state"], a["price"], b["state"], b["price"]),
            ("rejected", None, "cancelled", 900),
        )

        with self.assertRaises(ValueError):
            scan(
                lines.replace("Voluntary", "DayEnd").splitlines(),
                {KEY: dict(DAYS[KEY], opening=None, qty=0, amount=0)},
            )

    def test_price_band(self):
        self.assertEqual(
            [band(v, 900, 1000) for v in (None, 900, 901, 1000, 1001)],
            ["market", "floor", "below", "flat", "above"],
        )
        self.assertIsNone(gap_bp(1000, None))
        self.assertEqual(gap_bp(1000, 940), -600)


class TestSummary(unittest.TestCase):
    def test_deep_is_inclusive_and_no_trade_is_separate(self):
        from auction import summaries

        head = dict(batch="main", version="wait_budget", arm=316, seed=1397048164)
        sample = SAMPLE.replace("910", "950")
        days = {
            KEY: dict(DAYS[KEY], opening=950, amount=190000),
            (1, "000812"): dict(DAYS[KEY], opening=None, qty=0, amount=0),
        }
        roles, gaps, cases = summaries([(head, days, scan(sample.splitlines(), days))])
        self.assertEqual(len(cases), 2)
        row = next(
            r
            for r in roles
            if r["scope"] == "all" and r["deep"] and r["role"] == "Retail"
        )
        self.assertEqual(
            (row["below"], row["filled_below"], row["qty"], row["filled"]),
            (1, 200, 300, 200),
        )
        row = next(r for r in gaps if r["scope"] == "all" and r["seed"] == "all")
        self.assertEqual(
            (row["days"], row["traded"], row["deep"], row["min_bp"]), (2, 1, 1, -500)
        )

    def test_zero_open_does_not_imply_quotes_absent(self):
        from auction import summaries

        head = dict(batch="main", version="wait_budget", arm=316, seed=1397048164)
        rows = [
            i
            for i in SAMPLE.splitlines()
            if "Execution" not in i and "Terminated" not in i
        ]
        empty = dict(DAYS[KEY], opening=None, qty=0, amount=0)
        for shown, expect in [
            ([], "empty"),
            ([rows[1], rows[3]], "only_sell"),
            ([rows[0], rows[2]], "only_buy"),
            ([i.replace("Fixed(910)", "Fixed(991)") for i in rows], "no_cross"),
        ]:
            _, gaps, _ = summaries([(head, {KEY: empty}, scan(shown, {KEY: empty}))])
            self.assertEqual(gaps[0][expect], 1)
        with self.assertRaises(ValueError):
            summaries([(head, {KEY: empty}, scan(rows, {KEY: empty}))])

    def test_reference_path_includes_one_sided_dates(self):
        from auction import summaries

        head = dict(batch="main", version="wait_budget", arm=316, seed=1397048164)
        days = {(1, "300260"): dict(DAYS[KEY], opening=None, qty=0, amount=0)}
        sell = dict(
            day=1,
            code="300260",
            role="Retail",
            side="Sell",
            price=910,
            qty=300,
            filled=0,
            state="accepted",
            band="below",
            reason="PositionRisk",
        )
        _, gaps, cases = summaries([(head, days, [sell])])
        self.assertEqual(len(cases), 1)
        self.assertIsNone(cases[0]["gap_bp"])
        self.assertEqual(gaps[0]["only_sell"], 1)
