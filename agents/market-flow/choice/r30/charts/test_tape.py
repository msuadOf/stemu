"""典型日必须区分撮合前可跨、拍末价差、拒单和集合竞价。"""

import unittest

from evidence import parse, totals


def sample(**kw):
    data = dict(
        day="11",
        tick="16",
        order="12884909379",
        account="513",
        source="T",
        side="Sell",
        qty="300",
        price="30215",
        bid="30214",
        ask="30215",
        marketable="0",
        aggressive="0",
        passive="100",
        auction="0",
        closed_at="255",
        reason="DayEnd",
        rejection="",
        remaining="200",
    )
    data.update(kw)
    return data


class Checks(unittest.TestCase):
    def test_later_fill(self):
        order = parse(sample())
        self.assertEqual(order["order"], "12884909379")
        self.assertEqual(order["marketable"], 0)
        self.assertEqual(order["passive"], 100)
        with self.assertRaises(ValueError):
            parse(sample(marketable="1"))

    def test_no_opposing(self):
        order = parse(sample(bid=""))
        self.assertIsNone(order["bid"])
        with self.assertRaises(ValueError):
            parse(sample(bid="", marketable="1"))

    def test_immediate(self):
        order = parse(
            sample(
                price="30214",
                marketable="1",
                aggressive="200",
                passive="0",
                remaining="100",
            )
        )
        self.assertEqual(order["marketable"], 1)
        with self.assertRaises(ValueError):
            parse(
                sample(
                    price="30214",
                    marketable="1",
                    aggressive="299",
                    passive="0",
                    remaining="100",
                )
            )

    def test_no_active_auction(self):
        order = parse(
            sample(
                tick="5",
                bid="30250",
                marketable="",
                passive="0",
                auction="300",
                remaining="0",
                reason="Filled",
            )
        )
        self.assertIsNone(order["marketable"])
        with self.assertRaises(ValueError):
            parse(sample(tick="5", price="30214", marketable="1"))

    def test_rejected(self):
        order = parse(
            sample(
                reason="Aborted",
                price="",
                marketable="",
                rejection="PriceCageExceeded",
                passive="0",
                remaining="300",
            )
        )
        self.assertIsNone(order["marketable"])
        self.assertIsNone(order["price"])
        with self.assertRaises(ValueError):
            parse(
                sample(
                    reason="Aborted",
                    price="",
                    marketable="",
                    rejection="PriceCageExceeded",
                )
            )

    def test_double_entry(self):
        first = parse(sample())
        second = parse(
            sample(
                tick="17",
                price="30215",
                marketable="1",
                side="Buy",
                order="12884909380",
                aggressive="100",
                passive="0",
            )
        )
        self.assertEqual(totals([first, second]), dict(qty=100, b=1, s=1, tb=1, ts=1))
        with self.assertRaises(ValueError):
            totals([first])
        with self.assertRaises(ValueError):
            totals([first, second, first, second])

    def test_full_record(self):
        order = parse(
            sample(
                phase="Continuous",
                route="Fixed(30215)",
                style="",
                original="",
                plan="",
                review="",
                lower="27000",
                upper="33000",
            )
        )
        self.assertEqual(order["phase"], "Continuous")
        with self.assertRaises(ValueError):
            parse(sample(phase="ClosingAuction"))

    def test_same_history(self):
        from evidence import isolated

        first = parse(
            sample(
                account="525",
                source="P",
                order="12884909382",
                qty="2300",
                passive="0",
                remaining="2300",
            )
        ) | {"plan": "48"}
        changed = first | {"reason": "Voluntary", "closed_at": 20}
        out = isolated([first], [changed])
        self.assertEqual(out["main"]["children"], [first])
        self.assertEqual(out["review"]["children"], [changed])
        with self.assertRaises(ValueError):
            isolated([first], [changed | {"price": 30214}])
        with self.assertRaises(ValueError):
            isolated([first], [first])
        with self.assertRaises(ValueError):
            isolated([first, first | {"order": "129"}], [changed])

    def test_isolated_plan_fills(self):
        from evidence import replayed

        placed = parse(
            sample(
                account="525",
                source="P",
                order="12884909382",
                qty="2300",
                passive="0",
                remaining="2300",
                reason="Voluntary",
                closed_at="20",
            )
        ) | {"plan": "48"}
        sold = parse(
            sample(
                tick="21",
                account="525",
                source="P",
                order="12884909397",
                qty="1700",
                price="30214",
                passive="0",
                aggressive="1700",
                marketable="1",
                remaining="0",
                reason="Filled",
                closed_at="21",
            )
        ) | {"plan": "48"}
        bought = parse(
            sample(
                side="Buy",
                price="30214",
                order="12884909000",
                qty="1700",
                passive="1700",
                remaining="0",
                reason="Filled",
                closed_at="21",
            )
        ) | {"plan": ""}
        info = dict(
            order="12884909382",
            side="Sell",
            day="11",
            tick="20",
            account="525",
            plan="48",
            price="30215",
            qty="2300",
            end="Voluntary",
            result="filled",
            new_tick="21",
            new_price="30214",
            new_qty="1700",
            same_plan_qty="1700",
            same_plan_aggressive="1700",
            volume="1700",
            first_trade="21",
            two="0",
        )
        rows = [placed, sold, bought]
        trades = [dict(tick="21", qty="1700", buy="0", sell="1700", own="0")]
        replayed(info, rows, trades)
        closing = [
            x
            | {
                "tick": 253,
                "reason": "Filled",
                "order": str(i),
                "qty": 500,
                "auction": 500,
                "aggressive": 0,
                "passive": 0,
                "closed_at": 255,
            }
            for i, x in enumerate((sold, bought), 1)
        ]
        reported = info | {"same_plan_qty": "2200", "volume": "2200"}
        replayed(
            reported,
            rows + closing,
            trades + [dict(tick="255", qty="500", buy="0", sell="0", own="0")],
        )
        with self.assertRaises(ValueError):
            replayed(reported, rows + closing, trades)
        for changed in [
            dict(same_plan_qty="2300"),
            dict(new_tick="20"),
            dict(first_trade="20"),
            dict(two="1"),
            dict(volume="3400"),
            dict(plan="50"),
        ]:
            with self.assertRaises(ValueError):
                replayed(info | changed, rows, trades)
        with self.assertRaises(ValueError):
            replayed(info, [placed, sold | {"plan": "47"}, bought], trades)

    def test_phase_mismatch_and_no_path(self):
        extras = dict(
            route="Fixed(30215)",
            style="",
            original="",
            plan="",
            review="",
            lower="27000",
            upper="33000",
        )
        valid = sample(
            tick="11",
            phase="PreOpen",
            marketable="",
            reason="Aborted",
            rejection="PhaseRejected",
            passive="0",
            remaining="300",
            **extras,
        )
        self.assertEqual(parse(valid)["phase"], "PreOpen")
        with self.assertRaises(ValueError):
            parse(valid | {"phase": "ClosingAuction"})
        with self.assertRaises(ValueError):
            parse(valid | {"phase": "n/a"})

    def test_replay_source(self):
        from evidence import check_profile

        trial = {"seed": "503", "day": "11", "side": "Sell"}
        checked = {
            "original": {"count": 4, "trials": []},
            "200": {"count": 42, "trials": [trial]},
        }
        check_profile(checked)
        for bad in [
            {"original": {"count": 4, "trials": [trial]}},
            {"200": {"count": 42, "trials": [trial | {"side": "Buy"}]}},
            {"200": {"count": 42, "trials": []}},
        ]:
            with self.assertRaises(ValueError):
                check_profile(checked | bad)
